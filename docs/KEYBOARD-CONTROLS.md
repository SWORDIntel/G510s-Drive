# Complete G510/G510s controls on Debian 13

> Current workstation macro-key and mouse-button diagram: [CONTROLS-DIAGRAM.md](CONTROLS-DIAGRAM.md).

Target: Logitech USB IDs `046d:c22d` or `046d:c22e`; Linux 7.0.14-x-pve.
The G510 has one shared RGB keyboard zone. The Linux `hid-lg-g15` driver implements G1-G18, M1-M3, MR, L1-L5, and LED class devices natively. No DKMS module is required.

---

## 1. Native C++ Backend, Control Deck & Installation

The modern driver stack runs in the native C++ `g510deck-cpp` binary: the FTXUI control deck, plus the headless backend service (`g510deck-cpp --service`) that replaces the legacy Rust `g510d` daemon (LCD, RGB, macros, consumer-control evdev, and IPC). `g510ctl` remains available as the CLI utility.

```bash
# Build and test the C++ deck + backend
cmake -S deck-cpp -B deck-cpp/build -DCMAKE_BUILD_TYPE=Release
cmake --build deck-cpp/build -j30
./deck-cpp/build/backend_selftest
./deck-cpp/build/ipc_selftest
sudo install -m 755 deck-cpp/build/g510deck-cpp /usr/local/bin/

# Or install everything: binaries, udev rules, user units, desktop entries
./install.sh

# Optional legacy Rust fallback
cargo build --release --bin g510d --bin g510ctl
cargo test --release
```

---

## 2. Check Keyboard, Lighting, and IPC Devices

```bash
# Probe USB and evdev gaming nodes
g510ctl probe

# Query full status (hardware LEDs, profile, and daemon IPC status)
g510ctl status
```

---

## 3. Keyboard RGB Colour & Reactive Alerts

```bash
# Set live RGB colour
g510ctl rgb '#ff0000' --brightness 200
g510ctl rgb '#00dc00'

# Set USB power-on reset colour
g510ctl rgb '#0000ff' --target power-on

# Trigger reactive hardware lighting alert (flash 3 times in red)
g510ctl alert flash --color "#ff0000" --times 3

# Trigger reactive breathing pulse (sinusoidal pulse in cyan for 3.5s)
g510ctl alert pulse --color "#00ffff" --duration 3.5
```

These commands write to sysfs: `/sys/class/leds/g15::kbd_backlight` and `g15::power_on_backlight_val` using `multi_intensity` (RGB channels 0-255). Reactive alerts automatically restore the active profile's baseline RGB color once the animation completes.

---

## 4. M1/M2/M3 Profile & MR Recording

```bash
# Switch profile LED directly
g510ctl profile 1
g510ctl profile 2
g510ctl profile 3
```

When the backend service is running (`g510deck-cpp --service`, or the legacy Rust `g510d` fallback), pressing the physical **M1**, **M2**, or **M3** keys automatically switches the active macro map, updates the profile LED, switches the keyboard backlight theme (`#00dc00`, `#dc0000`, `#0000dc`), and renders an LCD toast confirmation.

### 54-Key Macro Configuration

Configuration is stored in `~/.config/g510s-drive/config.json` (mode `0600`):

```json
{
  "version": 1,
  "profiles": {
    "M1": {
      "G1": {"type": "keys", "keys": ["KEY_LEFTCTRL", "KEY_C"]},
      "G2": {"type": "keys", "keys": ["KEY_LEFTCTRL", "KEY_V"]},
      "G3": {"type": "exec", "argv": ["/usr/bin/git", "status"]}
    },
    "M2": {
      "G1": {"type": "exec", "argv": ["/usr/local/bin/g510ctl", "page", "3"]}
    },
    "M3": {
      "G1": {"type": "exec", "argv": ["/usr/bin/playerctl", "play-pause"]}
    }
  },
  "profile_rgb": {
    "M1": "#00dc00",
    "M2": "#dc0000",
    "M3": "#0000dc"
  }
}
```

Actions:
- `keys`: Injects key chords natively via `/dev/uinput` (no root required).
- `exec`: Spawns explicit binary argument arrays as the logged-in user.

### G6 / Terminal Launcher Binding

G-key actions are stored per-user in `~/.config/g510s-drive/config.json`; the repository defaults are demo actions rather than a terminal launcher. **You will want to rebind G6 to your own terminal** in each profile you use, for example:

```json
"G6": {"type": "exec", "argv": ["/home/john/.local/bin/arxant-terminal-launcher", "launch"]}
```

Replace the command with your terminal (`x-terminal-emulator`, `konsole`, `alacritty`, etc.). On the reference workstation G6 launches ARXANT Terminal in `M1`/`M2`/`M3`; the G502 thumb/F13 terminal launch was unbound (`~/.config/hax/xbindkeysrc` keeps only the Ctrl+Shift voice binding; the optional `g510-thumb-launch.service` is installed disabled with an empty `COMMAND` in `~/.config/g510/g502-thumb-launch.conf`).

### On-the-Fly Recording via MR Key

1. Press physical **MR** key: MR indicator LED turns ON, LCD displays toast `[RECORDING ARMED]`.
2. Press target G-key (e.g. **G1**): LCD displays `RECORDING: G1`.
3. Type keystroke sequence on the regular keyboard.
4. Press **MR** again to save: Sequence is written to `config.json`, MR LED turns OFF, LCD confirms `MACRO SAVED: G1`.

---

## 5. LCD Carousel, Buttons, and Media Keys

The 160×43 GamePanel LCD provides a multi-page carousel with physical button navigation:
- **L1**: Previous carousel page.
- **L2**: Next carousel page.
- **L5**: Jump to Home page (`[1/N:SYS]`).

### Page Switch via CLI / IPC

```bash
g510ctl page 1    # Jump to System & Thermals
g510ctl page 2    # Jump to Network & VPN Throughput
g510ctl page 3    # Jump to Security & Lab Ticker
g510ctl page 4    # Jump to MPRIS Media Player
g510ctl page 5    # Jump to AI Agent Status
```

### Toast Overlays

Display pop-up notification boxes over any screen:
```bash
g510ctl toast "BUILD COMPLETE\nAll tests passed!" --duration-ms 3000
```

### Media & Audio Mute Keys

The dedicated mute keys synchronize directly with PipeWire / PulseAudio:
- **Microphone Mute**: Toggles input source mute, displays LCD toast `MICROPHONE [MUTED]` / `[ACTIVE]`, and triggers amber flash alert.
- **Headphone Mute**: Toggles output sink mute with LCD toast.
- Query/toggle via CLI:
  ```bash
  g510ctl mute mic --toggle
  g510ctl mute audio --toggle
  ```

---

## 6. Backend Service (User Session)

The C++ backend runs in the systemd **user** session, not as a system boot service:

```bash
# Intentionally disabled in default.target; pulled in on demand by g510deck-watchdog.service
systemctl --user status g510-status.service
systemctl --user start g510-status.service
```

- `~/.config/systemd/user/g510-status.service` runs `/usr/local/bin/g510deck-cpp --service --interval 1.0` with `Environment=G510_SOCKET=/tmp/g510d.sock`.
- `g510deck-watchdog.service` (enabled at login) declares `Wants=g510-status.service` and launches the visible C++ deck.
- The legacy system units `g510-status.service` and `g510-watchdog.timer` are disabled/retired by `install.sh` and `tools/build-deb.sh`; the Rust `g510d` binary remains only as a compatibility fallback.
- Clients and plugins should resolve the socket via `G510_SOCKET`, then `/run/user/<uid>/g510d.sock` if present, otherwise `/tmp/g510d.sock`.

The backend uses kernel `hidraw` Output Report 3 directly on `/dev/g510-lcd`. The kernel driver `hid-lg-g15` is never unbound or detached, ensuring 100% stable typing and zero latency.

## 7. C++ Backend Architecture

`deck-cpp/src/backend/` ports the Rust daemon into the deck binary:
- LCD: `framebuffer`, `font6x10` (embedded-graphics ASCII font), `render`, `transport` (`hidraw` Output Report 3).
- Hardware: `leds` (sysfs RGB/power-on/profile LEDs), `alerts` (flash/pulse), `audio` (`pactl` mic/sink mute), `telemetry` (CPU, RAM, temperature, network, security, MPRIS, agent status).
- Input: `events` (G510 gaming keys; Consumer Control exclusive `EVIOCGRAB` on the dedicated `input1` volume/media node, explicitly rejecting any evdev interface advertising `KEY_A`, `KEY_ENTER`, or `KEY_SPACE` so the primary typing keyboard on `input0` is never grabbed) and `macros` (config JSON, `keys`/`exec`/recorded actions, `/dev/uinput` injector).
- Service: `ipc_server` (JSON-lines socket API compatible with existing plugins/`g502d`/`g510ctl`) and `service` (carousel loop, file-based IPC fallbacks, systemd watchdog notification).

The IPC `get_status` response keeps the legacy `"daemon": "g510d"` and `"version": "0.2.0"` fields for backward compatibility. To confirm which evdev node holds the Consumer Control grab, check `journalctl --user -u g510-status.service -n 20` and verify the reported `/dev/input/event*` path maps to `Logitech G510s Gaming Keyboard Consumer Control` rather than the primary typing keyboard.
