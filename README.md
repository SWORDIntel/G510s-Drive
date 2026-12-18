# Logitech G510 Control Deck ⌨️📺

> **A fast, lightweight, and modern Linux driver & desktop control deck for the Logitech G510 and G510s gaming keyboards.**  
> Native C++ backend and FTXUI control deck (Rust CLI and legacy daemons remain available). Gives you a working GamePanel LCD, custom RGB lighting, 54 macro shortcuts, and an interactive control center — without frozen typing or bloated background processes.

[![Release](https://img.shields.io/github/v/release/SWORDIntel/G510s-Drive?color=red&label=release)](https://github.com/SWORDIntel/G510s-Drive/releases)
[![License](https://img.shields.io/badge/license-GPL--2.0-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Debian%20%7C%20Ubuntu%20%7C%20Arch%20%7C%20Fedora-orange)](https://github.com/SWORDIntel/G510s-Drive)
[![RAM Usage](https://img.shields.io/badge/memory-~5%20MB%20RAM-brightgreen)](https://github.com/SWORDIntel/G510s-Drive)

---

## Why this exists

If you've ever tried using a Logitech G510 or G510s on modern Linux, you've probably run into the classic problems:
- Legacy `g15daemon` is unmaintained, requires ancient libraries, and frequently segfaults.
- Writing to the screen used to require detaching kernel drivers, which froze your typing while the LCD updated.
- Python-based rewrites consumed 50–100MB of RAM just to show a CPU graph.

**This project solves that cleanly:**
- **Zero typing lag**: Uses native Linux `hidraw` on Interface 1. The standard `hid-lg-g15` kernel driver stays attached, so your typing, media keys, and gaming switches never freeze.
- **Ultra-lightweight**: The LCD, RGB, macro and IPC backend is native C++ (`g510deck-cpp --service`), using only a few MB of RAM with no interpreter overhead.
- **Modern Desktop Ready**: Includes an interactive terminal UI (TUI), desktop Start Menu entry, app icons, and an extensible plugin system.

---

## What works out of the box

| Feature | Description |
|---|---|
| 📺 **160×43 GamePanel LCD** | Multi-screen carousel showing live CPU/RAM/temps, network speeds & IP, security stats, media player track info, and pop-up notifications. |
| 🎨 **Full RGB Backlighting** | Set any color or brightness, switch between profiles, or trigger pulsing / flashing reactive alert animations. |
| ⌨️ **54 Dedicated Macro Slots** | 18 physical G-keys across 3 profiles (M1, M2, M3). Map terminal commands, keystrokes (Copy, Paste, Undo), or app launchers. |
| 🔴 **On-The-Fly Macro Recording** | Hit the physical **MR** key, tap a G-key, type your shortcut, and hit **MR** again to save. |
| 🎛️ **Interactive Control Center** | The C++ FTXUI deck (`g510deck-cpp`) is the primary desktop interface and also hosts the background backend (`g510deck-cpp --service`), replacing the Rust `g510d` daemon. The legacy Rust TUI source is retained as an opt-in, non-default fallback (`cargo build --features legacy-tui --bin g510deck`); normal builds and packages do not compile or install it. |
| 🔊 **Audio & Mic Mute Sync** | Physical mute buttons automatically sync with PipeWire / PulseAudio and show status toasts on the LCD. |
| 🔌 **Custom Screen API** | Push your own custom dashboards or stats from Python, Bash, Node, or Go in 3 lines of code. |

---

## Quick Start: Get up and running in 30 seconds

### Option 1: Install the `.deb` package (Debian / Ubuntu / Linux Mint)

Download the latest `.deb` directly from the [GitHub Releases page](https://github.com/SWORDIntel/G510s-Drive/releases/latest) or install via terminal:

```bash
# Download and install the prebuilt package
sudo apt install ./g510-deck_0.2.0_amd64.deb
```

That's it! The installer automatically sets up udev permissions, installs the C++ deck and its user-session backend unit (pulled in at login by the deck watchdog), and adds the app to your Start Menu.

### Option 2: Build and install from source

If you want to compile locally or you're running a non-Debian distribution:

```bash
# 1. Clone the repository
git clone https://github.com/SWORDIntel/G510s-Drive.git
cd G510s-Drive

# 2. Run the automated installer
./install.sh
```

The installer builds the C++ deck/backend with CMake, builds the Rust CLI/legacy tools with Cargo,
installs binaries to `/usr/local/bin`, installs icons/desktop entries and the user-session
systemd units, and leaves the legacy system-level G510 service disabled. Building the G502 owner
requires Debian's `libsystemd-dev` (runtime: `libsystemd0`) for persistent, checked systemd state
queries.

---

## How to use it

The wired G502 HERO HID++ CLI offers read-only device/LED status, raw sector backup, offline
profile inspection, live read-only backup comparison and passive button/F13 observation. Guarded
write paths (`--authorized-write-restore`) cover a bounded spare-profile test, enabling or
disabling a second onboard profile with a one-flag directory update (`enable-spare-profile` /
`disable-spare-profile`), and copying one button binding from the active profile to the spare
(`copy-binding-to-spare`). General profile/firmware
flashing is still intentionally not exposed. See
[G502 driver status and limitations](docs/G502-DRIVER.md) before use. For the currently
configured keyboard macro and mouse button map, see
[Control Map — G510s keyboard & G502 HERO mouse](docs/CONTROLS-DIAGRAM.md).

### 1. Launch the Control Deck (TUI)

Launch **Logitech G510 Control Deck (C++)** from your desktop **Start Menu / Application Finder** under **Settings → Hardware**. From a terminal:

```bash
g510deck-cpp       # primary C++ / FTXUI deck
# Optional source fallback (not built by default): cargo build --features legacy-tui --bin g510deck
```

The C++ deck is both the UI client and, via `g510deck-cpp --service`, the backend daemon (LCD, RGB, macros, IPC); it has its own CMake project under `deck-cpp/` and is installed by `install.sh` and the Debian package builder. The legacy Rust `g510d` binary remains only as a compatibility fallback. The legacy Rust TUI source can be explicitly built with the `legacy-tui` feature. In the C++ Lighting tab, **Select M1/M2/M3** saves the active profile in `~/.config/g510s-drive/config.json`; the backend reapplies it at startup, including the power-on color. A user-level watchdog starts the visible deck at login, pulls in the disabled-by-default user `g510-status.service` backend on demand, and relaunches the deck only on launcher failure (a user quit is final).

### Backend service and login behavior

- `g510deck-cpp --service` is the merged C++ backend (LCD rendering/transport, RGB LEDs and alerts, macro engine/uinput, evdev G-key and consumer-control handling, JSON-lines IPC) and is the C++ port of the legacy Rust `g510d`.
- The user unit `g510-status.service` runs `g510deck-cpp --service --interval 1.0` with `G510_SOCKET=/tmp/g510d.sock`. It is intentionally **disabled** in `default.target`; `g510deck-watchdog.service` (enabled at login) pulls it in with `Wants=` and launches the visible deck.
- The legacy system `g510-status.service` and `g510-watchdog.timer` are disabled/retired. The old `g510d` binary remains installed only as a compatibility fallback.
- Build and test the C++ backend directly:
  ```bash
  cmake -S deck-cpp -B deck-cpp/build -DCMAKE_BUILD_TYPE=Release
  cmake --build deck-cpp/build -j30
  ./deck-cpp/build/backend_selftest
  ./deck-cpp/build/ipc_selftest
  ```

### G6 / terminal launcher note

G-key bindings are per-user in `~/.config/g510s-drive/config.json`; the repository defaults contain demo actions. **You will want to rebind G6 to your own terminal**, for example in each of `M1`, `M2`, and `M3`:

```json
"G6": {"type": "exec", "argv": ["/home/john/.local/bin/arxant-terminal-launcher", "launch"]}
```

Use any terminal command path. On the reference workstation G6 launches ARXANT Terminal in all profiles, and the G502 thumb/F13 terminal launch was unbound (`~/.config/hax/xbindkeysrc` keeps only the Ctrl+Shift voice binding; the optional `g510-thumb-launch.service` is installed disabled with an empty `COMMAND`).

```text
┌── Logitech G510 Control Deck ──────────────────────────────────────────────────────────────┐
│ [1: Lighting & RGB]   [2: Macro Keys]   [3: LCD Screens]   [4: Audio & Hardware]          │
├─────────────────────────────────────────────────────────────────────────────────────────────┤
│  Color Palette:                                Brightness: [====================] 100%      │
│  [● Dev Green]   [● Security Red]  [● Media Blue]                                          │
│  [● Amber Glow]  [● Cyan Wave]     [● Royal Purple]                                         │
│                                                                                             │
│  G-Key Assignments (Profile: M2 Security Lab - Red):                                        │
│  G1: Open Terminal       G7: Git Status             G13: Copy (Ctrl+C)                     │
│  G2: System Monitor      G8: Clear Screen           G14: Paste (Ctrl+V)                    │
│  G3: Network Page        G9: Diagnostic Toast       G15: Undo (Ctrl+Z)                     │
│                                                                                             │
│  Keybindings: Tab: Switch Tab | ↑/↓: Navigate | ←/→: Adjust | Enter: Apply | q: Quit        │
└─────────────────────────────────────────────────────────────────────────────────────────────┘
```

- **Tab**: Cycle between tabs (Lighting, Macros, LCD screens, Audio diagnostics).
- **Arrow Keys**: Pick color swatches, adjust brightness slider, or navigate G-keys.
- **Enter / Space**: Apply colors or open the action preset picker.
- **q / Esc**: Exit cleanly.

---

### 2. Using the physical keyboard controls

You don't need any software open while working or gaming. Use the keyboard's hardware buttons directly:

- **LCD Buttons (under the screen)**:
  - **L1 / L2**: Flip between screens (CPU & Thermals, Network & IP, Security, Media Player, Custom Plugins).
  - **L5 (Menu)**: Jump straight back to Screen 1 (System stats).
- **M-Keys (top left)**:
  - **M1**: Daily Driving / Coding profile (Backlight: Green).
  - **M2**: Security / System Lab profile (Backlight: Red).
  - **M3**: Multimedia & Streaming profile (Backlight: Blue).
- **MR Key (Quick Record)**:
  - Tap **MR** (indicator LED lights up).
  - Tap the G-key you want to program (e.g. **G1**).
  - Type your shortcut or command.
  - Tap **MR** again to save.
- **Mute Buttons**:
  - Headphone and mic mute buttons toggle your system audio in PipeWire/PulseAudio and display visual toasts on the LCD.

---

## Handy CLI Commands

Prefer the command line? `g510ctl` lets you script or control everything:

```bash
# Change keyboard color
g510ctl rgb red              # Pure red
g510ctl rgb '#00ffcc'        # Custom hex color
g510ctl rgb green --brightness 128

# Switch M-profile
g510ctl profile 1            # M1
g510ctl profile 2            # M2 (Red)

# Pop up a notification overlay on the LCD
g510ctl toast "Build Completed in 12s!"

# Switch LCD page directly
g510ctl page 1               # System stats (CPU/RAM/Temp)
g510ctl page 2               # Network speeds & IP
g510ctl page 4               # Spotify/Media player

# Trigger a reactive alert animation (great for build scripts or alarms)
g510ctl alert flash --color "#ff0000" --times 3
g510ctl alert pulse --color "#00ffff" --duration 4.0

# Toggle microphone mute
g510ctl mute mic --toggle
```

---

## Custom LCD Plugins (Make your own screens)

You can write plugins in any language. The backend service listens on a standard local Unix socket (`G510_SOCKET`, defaulting to `/run/user/<uid>/g510d.sock` when present, otherwise `/tmp/g510d.sock`) using simple JSON messages.

### Example: Python Script (under 10 lines)

```python
import json, os, socket

sock_path = os.environ.get("G510_SOCKET") or (
    f"/run/user/{os.getuid()}/g510d.sock"
    if os.path.exists(f"/run/user/{os.getuid()}/g510d.sock") else "/tmp/g510d.sock")
sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
sock.connect(sock_path)

# Register a custom screen in the carousel
sock.sendall(json.dumps({
    "cmd": "register_page",
    "id": "my_stats",
    "title": "STATS",
    "line1": "Servers:  12 Online",
    "line2": "Database: Healthy",
    "line3": "Latency:  14ms",
    "bar": 92.0
}).encode() + b"\n")
```

Ready-to-run reference plugins included in `examples/plugins/`:
- `hax_cockpit.py`: Live AI agent telemetry, active `hax`/`agy` subagents, token burn rates, account rotation, context gauge, and 429 quota alerts.
- `disk_monitor.py`: Real-time storage filesystem usage and capacity progress bar.
- `clock_ticker.sh`: Minimalist shell clock and system uptime ticker.

See [docs/PLUGINS.md](docs/PLUGINS.md) for full API documentation, wire protocol details, and systemd service templates.

---

## Building a `.deb` package for release

The repository includes a packaging tool that builds standard, reproducible Debian packages:

```bash
# Build the package (saved to dist/g510s-drive_<version>_<arch>.deb)
./tools/build-deb.sh
# or:
./install.sh --deb

# Build and automatically publish to GitHub Releases (via GitHub CLI):
./tools/build-deb.sh --release
```

---

## Frequently Asked Questions (FAQ)

#### Does typing freeze when the screen updates?
**No.** Older legacy tools detached the keyboard driver to send USB frames, causing dropped keystrokes. This driver writes directly to the Linux kernel `hidraw` interface for the LCD while leaving the keyboard input driver completely intact.

#### Can the volume-roller `EVIOCGRAB` block normal keyboard typing?
**No.** Although the G510s primary keyboard node (`input0`) also advertises `KEY_VOLUMEDOWN`/`KEY_VOLUMEUP`, both `g510deck-cpp --service` (`deck-cpp/src/backend/events.cpp`) and legacy `g510d` (`src/events.rs`) explicitly reject any evdev interface advertising `KEY_A`, `KEY_ENTER`, or `KEY_SPACE` before acquiring `EVIOCGRAB`, ensuring only the dedicated `Consumer Control` node (`input1`) is grabbed.

#### Do I need to run `sudo` to use `g510ctl` or the TUI?
**No.** The installer deploys udev rules that grant your user session access through the standard `plugdev` group and `uaccess` tags.

#### How do I remove it if I ever want to?
Simply run:
```bash
sudo ./install.sh --uninstall
# or if installed via .deb:
sudo apt remove g510s-drive
```
It cleans up all binaries, desktop entries, icon files, udev rules, and systemd units cleanly without leaving residue.

---

## License

Released under the **GNU General Public License v2.0 or later** (GPL-2.0-or-later). See [`LICENSE`](LICENSE) for details.
All Logitech, GamePanel, and G510s trademarks belong to Logitech International S.A.
