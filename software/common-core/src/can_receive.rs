//! The loop that takes frames off the CAN controller, shared by both
//! firmwares. The controller itself is behind [`CanReceiver`], so what
//! happens on bus errors can be tested on the host.

/// The receiving side of a CAN controller.
#[allow(async_fn_in_trait, reason = "single-threaded executor, no Send needed")]
pub trait CanReceiver {
    type Frame;
    type Error;

    /// Waits for the next frame. In the bus-off state the driver doesn't
    /// wait: it returns an error at once, every time.
    async fn receive(&mut self) -> Result<Self::Frame, Self::Error>;

    /// Whether the controller has taken itself off the bus after too many
    /// transmit errors. It stays off until [`recover`](Self::recover).
    fn is_bus_off(&self) -> bool;

    /// Starts the way back onto the bus; it completes once the controller
    /// has seen the bus idle for long enough.
    fn recover(&mut self);

    /// Waits before the next attempt, so other tasks run.
    async fn pause(&mut self);

    fn log_error(&mut self, error: Self::Error);
}

/// Hands every received frame to `dispatch`, forever. While the controller
/// is bus-off (a short circuit, a transceiver without power, ...) it tries
/// to get back onto the bus once per [`pause`](CanReceiver::pause) and
/// leaves the rest of the time to the other tasks.
pub async fn receive_loop<R: CanReceiver>(
    receiver: &mut R,
    mut dispatch: impl AsyncFnMut(R::Frame),
) -> ! {
    loop {
        match receiver.receive().await {
            Ok(frame) => dispatch(frame).await,
            Err(error) => {
                receiver.log_error(error);
                if receiver.is_bus_off() {
                    receiver.recover();
                    receiver.pause().await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::{Cell, RefCell};
    use core::future::{poll_fn, Future};
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    extern crate std;
    use std::collections::VecDeque;
    use std::vec::Vec;

    #[derive(Debug, PartialEq)]
    enum Error {
        BusOff,
        Overrun,
    }

    /// The controller as the ESP32's driver behaves: queued results first,
    /// then an immediate error for as long as it is bus-off.
    #[derive(Default)]
    struct Controller {
        queue: RefCell<VecDeque<Result<u8, Error>>>,
        bus_off: Cell<bool>,
        /// Whether the bus is idle, so that a recovery succeeds.
        wiring_ok: Cell<bool>,
        /// Whether the pause between two attempts is over.
        pause_over: Cell<bool>,
        receives: Cell<u32>,
        recoveries: Cell<u32>,
        errors: Cell<u32>,
    }

    impl CanReceiver for &Controller {
        type Frame = u8;
        type Error = Error;

        async fn receive(&mut self) -> Result<u8, Error> {
            self.receives.set(self.receives.get() + 1);
            assert!(
                self.receives.get() < 1000,
                "the receive loop spins without letting any other task run"
            );
            poll_fn(|_| match self.queue.borrow_mut().pop_front() {
                Some(result) => Poll::Ready(result),
                None if self.bus_off.get() => Poll::Ready(Err(Error::BusOff)),
                None => Poll::Pending,
            })
            .await
        }

        fn is_bus_off(&self) -> bool {
            self.bus_off.get()
        }

        fn recover(&mut self) {
            self.recoveries.set(self.recoveries.get() + 1);
            if self.wiring_ok.get() {
                self.bus_off.set(false);
            }
        }

        async fn pause(&mut self) {
            poll_fn(|_| match self.pause_over.replace(false) {
                true => Poll::Ready(()),
                false => Poll::Pending,
            })
            .await
        }

        fn log_error(&mut self, _: Error) {
            self.errors.set(self.errors.get() + 1);
        }
    }

    /// Runs the loop on `controller`; `steps` gets a function that polls it
    /// once and one that returns the frames dispatched so far.
    fn run(controller: &Controller, steps: impl FnOnce(&mut dyn FnMut(), &dyn Fn() -> Vec<u8>)) {
        let frames = RefCell::new(Vec::new());
        let mut receiver = controller;
        let mut task = pin!(receive_loop(&mut receiver, async |frame| frames
            .borrow_mut()
            .push(frame)));
        let mut cx = Context::from_waker(Waker::noop());
        steps(
            &mut || assert!(task.as_mut().poll(&mut cx).is_pending()),
            &|| frames.borrow().clone(),
        );
    }

    #[test]
    fn bus_off_lets_other_tasks_run() {
        let controller = Controller::default();
        controller.bus_off.set(true);
        run(&controller, |poll, _| {
            // Returns at all: a poll that never ends stops the whole firmware.
            poll();
            assert_eq!(controller.receives.get(), 1);
            // Still in the pause: no further attempt.
            poll();
            assert_eq!(controller.receives.get(), 1);
        });
    }

    #[test]
    fn retries_recovery_until_the_bus_works_again() {
        let controller = Controller::default();
        controller.bus_off.set(true);
        run(&controller, |poll, frames| {
            poll();
            assert_eq!(controller.recoveries.get(), 1);
            controller.pause_over.set(true);
            poll();
            assert_eq!(controller.recoveries.get(), 2);

            controller.wiring_ok.set(true);
            controller.pause_over.set(true);
            poll();
            assert!(!controller.bus_off.get());
            controller.queue.borrow_mut().push_back(Ok(7));
            controller.pause_over.set(true);
            poll();
            assert_eq!(frames(), [7]);
        });
    }

    #[test]
    fn other_errors_do_not_delay_the_next_frame() {
        let controller = Controller::default();
        controller
            .queue
            .borrow_mut()
            .extend([Ok(1), Err(Error::Overrun), Ok(2)]);
        run(&controller, |poll, frames| {
            poll();
            assert_eq!(frames(), [1, 2]);
            assert_eq!(controller.errors.get(), 1);
            assert_eq!(controller.recoveries.get(), 0);
        });
    }
}
