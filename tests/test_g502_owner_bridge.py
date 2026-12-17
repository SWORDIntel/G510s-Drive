"""Offline tests for the optional rainbow->Rust-owner bridge; no HID++ or pointer access."""
import importlib.util
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1] / "examples" / "plugins"


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class G502OwnerBridgeTests(unittest.TestCase):
    def test_owner_led_sends_only_bounded_ram_rgb_request(self):
        rainbow = load("rainbow")
        with tempfile.TemporaryDirectory() as directory:
            path = str(Path(directory) / "owner.sock")
            listener = socket.socket(socket.AF_UNIX)
            listener.bind(path)
            listener.listen(1)
            captured = []

            def reply():
                with listener.accept()[0] as client:
                    captured.append(client.recv(256))
                    client.sendall(b'{"ok":true,"data":{"persistent":false}}\n')

            worker = threading.Thread(target=reply)
            worker.start()
            try:
                rainbow.OwnerLed(path).set_color(12, 34, 56)
            finally:
                worker.join(timeout=2)
                listener.close()
            self.assertEqual(captured, [b'{"cmd": "set_rgb", "rgb": [12, 34, 56]}\n'])

    def test_legacy_keyboard_rgb_sync_never_commits_a_profile_sector(self):
        deck = load("g502_deck")
        plugin = object.__new__(deck.G502DeckPlugin)
        plugin.rgb_sync = True
        plugin.g502 = Mock()
        plugin.last_synced_rgb = None
        mouse = Mock()
        with patch.object(deck, "get_keyboard_rgb", return_value=(220, 0, 0)):
            plugin.sync_rgb(mouse)
            plugin.sync_rgb(mouse)
        plugin.g502.set_color.assert_called_once_with(220, 0, 0, persist=False)
        plugin.g502.ensure_dpi_led_on.assert_called_once_with()
        mouse.commit.assert_not_called()
        self.assertEqual(plugin.last_synced_rgb, (220, 0, 0))

    def test_legacy_profile_switch_commits_selection_once_then_resyncs_rgb_in_ram(self):
        deck = load("g502_deck")
        plugin = object.__new__(deck.G502DeckPlugin)
        plugin.sock_path = "/unused"
        plugin.rgb_sync = True
        plugin.last_synced_rgb = (220, 0, 0)
        plugin.g502 = Mock()
        first, second = Mock(), Mock()
        first.index, second.index = 0, 1
        first.disabled = second.disabled = False
        first.is_active, second.is_active = True, False
        second.report_rate = 1000
        mouse = Mock(profiles=[first, second], active_profile=first)
        with patch.object(deck, "send_ipc"), patch.object(deck, "get_keyboard_rgb", return_value=(220, 0, 0)):
            plugin.cycle_profile(mouse)
            self.assertIsNone(plugin.last_synced_rgb)
            plugin.sync_rgb(mouse)
        mouse.commit.assert_called_once_with()
        second.set_active.assert_called_once_with()
        plugin.g502.set_color.assert_called_once_with(220, 0, 0, persist=False)
        self.assertEqual(plugin.last_synced_rgb, (220, 0, 0))

    def test_managed_restart_refuses_legacy_hidraw_and_ratbag(self):
        rainbow = load("rainbow")
        with patch.object(rainbow, "owner_socket", return_value=None), \
                patch.object(rainbow, "owner_managed", return_value=True):
            self.assertIsNone(rainbow.load_g502())
            self.assertEqual(rainbow.load_ratbag(), (None, None, None))
        hid = load("g502_hid")
        result = type("Result", (), {"stdout": "enabled\n"})()
        with patch.object(hid.os.path, "exists", return_value=False), \
                patch.object(hid.subprocess, "run", return_value=result), \
                patch.object(hid.glob, "glob") as nodes:
            with self.assertRaises(hid.G502LedError):
                hid.discover()
            nodes.assert_not_called()

    def test_unknown_owner_state_refuses_legacy_writers(self):
        rainbow = load("rainbow")
        hid = load("g502_hid")
        for state in ("", "unknown", "enabled-runtime"):
            result = type("Result", (), {"stdout": state + "\n"})()
            with patch.object(rainbow.subprocess, "run", return_value=result):
                self.assertTrue(rainbow.owner_managed())
            with patch.object(hid.os.path, "exists", return_value=False), \
                    patch.object(hid.subprocess, "run", return_value=result):
                with self.assertRaises(hid.G502LedError):
                    hid._check_owner()
        for error in (OSError("systemctl unavailable"),
                      subprocess.TimeoutExpired("systemctl", 2)):
            with patch.object(rainbow.subprocess, "run", side_effect=error):
                self.assertTrue(rainbow.owner_managed())
            with patch.object(hid.os.path, "exists", return_value=False), \
                    patch.object(hid.subprocess, "run", side_effect=error):
                with self.assertRaises(hid.G502LedError):
                    hid._check_owner()
        result = type("Result", (), {"stdout": "disabled\n"})()
        with patch.object(rainbow.subprocess, "run", return_value=result):
            self.assertFalse(rainbow.owner_managed())
        with patch.object(hid.os.path, "exists", return_value=False), \
                patch.object(hid.subprocess, "run", return_value=result):
            hid._check_owner()

    def test_raw_helper_refuses_live_owner_before_discovery(self):
        hid = load("g502_hid")
        with patch.object(hid.os.path, "exists", return_value=True), \
                patch.object(hid.socket, "socket") as endpoint, \
                patch.object(hid.glob, "glob") as nodes:
            endpoint.return_value.__enter__.return_value.connect.return_value = None
            with self.assertRaises(hid.G502LedError):
                hid.discover()
            nodes.assert_not_called()


if __name__ == "__main__":
    unittest.main()
