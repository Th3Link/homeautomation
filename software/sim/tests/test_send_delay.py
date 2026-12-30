"""Sensor boards powered up together measure in step. Their BME680 readings
must not all go onto the bus in the same moment, interval after interval."""

import threading
import time

import pytest

BOARDS = 6
ROUNDS = 4
# A 3 s measuring cycle and a send interval of 10 s: every fourth measurement.
PERIOD = 12.0
MAX_DELAY = 2.0


@pytest.fixture(scope="module")
def rounds(start_sim, tmp_path_factory):
    """When each board sent its temperature, per round, after all of them
    were powered up at once."""
    topology = tmp_path_factory.mktemp("send-delay") / "boards.toml"
    topology.write_text("".join(
        f'[[node]]\nname = "board-{i}"\ntype = "button"\nid = {40 + i}\nbus = "vcan-test"\n'
        'extension = "sensors"\nsensors = ["bme680"]\nconsole = ["sensor-interval 10"]\n'
        for i in range(BOARDS)))
    with start_sim(topology) as sim:
        since = sim.mark()
        restarts = [threading.Thread(target=board.restart) for board in sim.chips]
        for t in restarts:
            t.start()
        for t in restarts:
            t.join()
        sent = {board.name: [] for board in sim.chips}
        deadline = time.time() + (ROUNDS + 1) * PERIOD + 10
        while time.time() < deadline and min(map(len, sent.values())) < ROUNDS:
            time.sleep(0.5)
            for times in sent.values():
                times.clear()
            for e in sim.events(since):
                if e["kind"] == "can" and e["message"] == "TemperatureSensor" and e["chip"] in sent:
                    sent[e["chip"]].append(e["t"])
    assert min(map(len, sent.values())) >= ROUNDS, f"a board stopped sending: {sent}"
    return list(zip(*(times[:ROUNDS] for times in sent.values())))


def test_boards_do_not_send_at_once(rounds):
    spreads = [max(times) - min(times) for times in rounds]
    # Six random delays of 0-2 s are within 0.2 s of each other once in
    # 17,000 rounds.
    assert min(spreads) > 0.2, f"all boards sent within {min(spreads) * 1000:.0f} ms"


def test_the_delay_is_drawn_anew_and_keeps_the_interval(rounds):
    intervals = [b - a for before, after in zip(rounds, rounds[1:]) for a, b in zip(before, after)]
    assert max(intervals) - min(intervals) > 0.2, "the boards stay in step"
    # The delay shifts the sending, not the measuring: no cycle is missed.
    assert all(abs(i - PERIOD) < MAX_DELAY + 0.5 for i in intervals), intervals
