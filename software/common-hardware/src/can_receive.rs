//! [`common_core::can_receive`]'s loop on the ESP32's TWAI0 controller.

use common_core::can_receive::{receive_loop, CanReceiver};
use embassy_time::{Duration, Timer};
use esp_hal::peripherals::TWAI0;
use esp_hal::twai::{EspTwaiError, EspTwaiFrame, TwaiRx};
use esp_hal::Async;

/// Between two attempts to get back onto the bus. The recovery itself takes
/// 128 * 11 bits, 28 ms at 50 kbit/s.
const RECOVERY_INTERVAL: Duration = Duration::from_secs(1);

/// Must hold TWAI0's receiver: the recovery goes to that controller.
struct Twai0Receiver(TwaiRx<'static, Async>);

impl CanReceiver for Twai0Receiver {
    type Frame = EspTwaiFrame;
    type Error = EspTwaiError;

    async fn receive(&mut self) -> Result<EspTwaiFrame, EspTwaiError> {
        self.0.receive_async().await
    }

    fn is_bus_off(&self) -> bool {
        TWAI0::regs().status().read().bus_off_st().bit_is_set()
    }

    /// `Twai::initiate_recovery`, which is gone once the driver is split
    /// into its two halves: bus-off parks the controller in reset mode, and
    /// leaving that starts the recovery.
    fn recover(&mut self) {
        let mode = TWAI0::regs().mode();
        mode.modify(|_, w| w.reset_mode().set_bit());
        mode.modify(|_, w| w.reset_mode().clear_bit());
    }

    async fn pause(&mut self) {
        Timer::after(RECOVERY_INTERVAL).await;
    }

    fn log_error(&mut self, error: EspTwaiError) {
        crate::console_log!("recv error: {error:?}");
    }
}

/// Hands every frame TWAI0 receives to `dispatch`, forever, and brings the
/// controller back after a bus-off.
pub async fn receive_twai0(
    rx: TwaiRx<'static, Async>,
    dispatch: impl AsyncFnMut(EspTwaiFrame),
) -> ! {
    receive_loop(&mut Twai0Receiver(rx), dispatch).await
}
