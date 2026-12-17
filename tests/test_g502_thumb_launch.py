"""End-to-end test for tools/g502-thumb-launch without real hardware.

Runs the daemon against a uinput virtual mouse so the learn path, debounce,
command spawn and config persistence are exercised for real: only the
physical G502 node is substituted.
"""
import select
import sys
import tempfile
import threading
import time
import unittest
from importlib.machinery import SourceFileLoader
from pathlib import Path

import evdev
from evdev import ecodes

REPO = Path(__file__).resolve().parent.parent
TOOL = REPO / "tools" / "g502-thumb-launch"


def load_tool():
    loader = SourceFileLoader("g502_thumb_launch", str(TOOL))
    module = type(sys)("g502_thumb_launch")
    loader.exec_module(module)
    return module


class ThumbLaunchTests(unittest.TestCase):
    DEVICE_NAME = "G502 HERO Gaming Mouse (test)"

    def setUp(self):
        self.module = load_tool()
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.conf = root / "g502-thumb-launch.conf"
        self.marker = root / "launched"
        self.module.CONF_PATH = self.conf
        self.module.LOG_PATH = root / "launch.log"
        self.virtual = None
        self.device = None
        try:
            self.virtual = evdev.UInput(
                {
                    ecodes.EV_KEY: [ecodes.BTN_LEFT, ecodes.BTN_TASK],
                    ecodes.EV_REL: [ecodes.REL_X, ecodes.REL_Y],
                },
                name=self.DEVICE_NAME,
            )
        except (PermissionError, OSError):
            self.skipTest("/dev/uinput not writable")
        node = self._wait_node()
        if node is None:
            self.skipTest("uinput device node did not appear")
        try:
            self.device = evdev.InputDevice(node)
        except PermissionError:
            self.skipTest("uinput device node is not readable (needs root)")
        self.module.find_mouse = lambda: self.device
        self.thread = None

    def _wait_node(self):
        for _ in range(50):
            for entry in Path("/sys/class/input").glob("event*"):
                try:
                    if entry.joinpath("device/name").read_text().strip() == self.DEVICE_NAME:
                        return f"/dev/input/{entry.name}"
                except OSError:
                    continue
            time.sleep(0.05)
        return None

    def tearDown(self):
        # Unblock read_loop and stop the retry loop before the device goes away,
        # otherwise the daemon can log while the temp dir is being removed.
        self.module.find_mouse = lambda: None
        if self.device is not None:
            self.device.close()
        if self.thread is not None:
            self.thread.join(timeout=5)
        if self.virtual is not None:
            self.virtual.close()
        self.tmp.cleanup()

    def start(self, **overrides):
        cfg = dict(self.module.DEFAULTS)
        # The test binds by learn mode, like a first run on the real mouse.
        cfg.update(BUTTON="AUTO", LEARN_SECONDS="20",
                   COMMAND=f"touch {self.marker}", DEBOUNCE_MS="600")
        cfg.update(overrides)
        self.thread = threading.Thread(
            target=self.module.run, args=(cfg,), daemon=True
        )
        self.thread.start()
        time.sleep(0.3)  # let the listener reach read_loop

    def press(self, code):
        self.virtual.write(ecodes.EV_KEY, code, 1)
        self.virtual.syn()
        self.virtual.write(ecodes.EV_KEY, code, 0)
        self.virtual.syn()

    def test_learn_binds_pressed_button_and_launches(self):
        self.start()
        self.press(ecodes.BTN_TASK)
        for _ in range(50):
            if self.marker.exists():
                break
            time.sleep(0.05)
        self.assertTrue(self.marker.exists(), "command did not run")
        text = self.conf.read_text()
        self.assertIn("BUTTON=BTN_TASK", text)
        self.assertIn(f"COMMAND=touch {self.marker}", text)

    def test_primary_click_is_never_learned(self):
        self.start()
        self.press(ecodes.BTN_LEFT)
        time.sleep(0.4)
        self.assertFalse(self.marker.exists(), "left click must be ignored")
        self.assertFalse(self.conf.exists())

    def _wait_relay(self, seconds=5.0):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            for entry in Path("/sys/class/input").glob("event*"):
                try:
                    name = entry.joinpath("device/name").read_text().strip()
                except OSError:
                    continue
                if name.endswith("(relay)"):
                    try:
                        return evdev.InputDevice(f"/dev/input/{entry.name}")
                    except OSError:
                        continue
            time.sleep(0.05)
        return None

    def test_grab_mode_relays_input_and_swallows_the_button(self):
        self.start(BUTTON="BTN_TASK", MODE="grab", DEBOUNCE_MS="0")
        relay = self._wait_relay()
        self.assertIsNotNone(relay, "grab mode did not create a relay device")
        try:
            self.virtual.write(ecodes.EV_REL, ecodes.REL_X, 5)
            self.virtual.syn()
            self.press(ecodes.BTN_TASK)
            collected = []
            deadline = time.monotonic() + 3
            while time.monotonic() < deadline:
                ready, _, _ = select.select([relay.fd], [], [], 0.1)
                if ready:
                    collected.extend(relay.read())
            seen = {(event.type, event.code) for event in collected}
            self.assertIn((ecodes.EV_REL, ecodes.REL_X), seen, "motion was not relayed")
            self.assertNotIn((ecodes.EV_KEY, ecodes.BTN_TASK), seen, "button leaked through")
            for _ in range(40):
                if self.marker.exists():
                    break
                time.sleep(0.05)
            self.assertTrue(self.marker.exists(), "command did not run")
        finally:
            relay.close()

    def test_debounce_allows_one_launch_per_window(self):
        self.start(BUTTON="BTN_TASK", DEBOUNCE_MS="5000")
        self.press(ecodes.BTN_TASK)
        self.press(ecodes.BTN_TASK)
        for _ in range(40):
            if self.marker.exists():
                break
            time.sleep(0.05)
        self.assertTrue(self.marker.exists())
        # Second press inside the debounce window must not re-run the command.
        self.marker.unlink()
        self.press(ecodes.BTN_TASK)
        time.sleep(0.5)
        self.assertFalse(self.marker.exists(), "debounce did not suppress")

    def test_second_instance_exits_without_stealing_the_button(self):
        self.start(BUTTON="BTN_TASK", COMMAND="/bin/true")
        self.assertEqual(self.module.run(self.module.load_config()), 0)

    def test_unknown_key_name_falls_back_to_learning(self):
        self.conf.write_text("BUTTON=BTN_NOT_A_KEY\nCOMMAND=/bin/true\n")
        cfg = self.module.load_config()
        self.assertEqual(cfg["BUTTON"], "BTN_NOT_A_KEY")
        # run() must not raise or exit: it relearns instead.
        thread = threading.Thread(target=self.module.run, args=(cfg,), daemon=True)
        thread.start()
        time.sleep(0.3)
        self.assertTrue(thread.is_alive())


if __name__ == "__main__":
    unittest.main()
