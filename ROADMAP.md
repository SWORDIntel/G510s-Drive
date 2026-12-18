# G510-Deck (Logitech G510 Control Deck) — Project Roadmap

A modern Linux hardware control deck and driver for the Logitech G510 and G510s Gaming Keyboard (`046d:c22d` / `046d:c22e`) on Debian 13 (Trixie) and Linux 7.x kernels.

---

## Phase 1: Foundation, Driver Modernization & Hardware Validation
- [x] Clone and synchronize branches (`modernize/debian13-g510-lcd` merged into `master`).
- [x] Configure persistent udev rules (`/etc/udev/rules.d/70-logitech-g510.rules`) for non-root seat access.
- [x] Implement non-intrusive Linux `hidraw` Output Report 3 transport (`/dev/g510-lcd`).
- [x] Preserve kernel `hid-lg-g15` driver attachment to eliminate keyboard freeze and input stalls.
- [x] Deploy persistent background system status monitor (`g510-status.service`).
- [x] Verify sysfs RGB backlighting (`g15::kbd_backlight`) and M1–M3 profile indicator LEDs.
- [x] Validate automated headless and packet-packing test suite (22/22 unit tests passing).
- [x] Migrate driver transport, daemon, and CLI to native Rust (`g510d`, `g510ctl`), slashing daemon RSS from 11MB to 1.1MB with zero-allocation HID frame packing and 12/12 Rust unit tests.

---

## Phase 2: Multi-Page Interactive LCD Ecosystem (160×43 GamePanel)
- [x] **Interactive Page Carousel**: Multi-page switching driven by physical buttons L1 (Prev), L2 (Next), and L5 (Menu/Home) + CLI page controls.
- [x] **System & Thermal Applet**: Live CPU % bar, RAM % bar, thermal sensors (°C), and 1-minute load average.
- [x] **Network & Tunnel Applet**: Active interface discovery, IP display, live RX/TX rate speedometers (kB/s), and VPN detection.
- [x] **Security & Lab Ticker**: Failed SSH attempts in last hour, active QEMU/KVM VMs, and Docker container count.
- [x] **AI Agent Activity Indicator**: Real-time status display for workbench coding assistants (`STATE`, `TASK`, `ROLE`).
- [x] **MPRIS Media Player Applet**: Currently playing track, artist name, and playback status via `playerctl`.
- [x] ~~**Crypto & Node Sync Applet**~~: *Superseded by Extensible IPC Plugin Engine (User directive: out-of-scope in favor of developer plugin API).*
- [x] **Notification Toast Engine**: Pop-up overlay box on the LCD for desktop notifications and CLI triggers (`g510ctl toast`).

---

## Phase 3: Macro Matrix & Profile Orchestration (54 Slots)
- [x] **Profile M1 (Development & Daily Driving — Green `#00dc00`)**:
  - G1–G6: Workspace and window navigation (Terminal, Konsole, Git status, cargo check, test, release).
  - G7–G12: Git automation shortcuts, terminal clear, system status toasts, and agent page jump.
  - G13–G18: Keystroke combos & macros (Copy, Paste, Find, G16 Unicode Lenny Face `( ͡° ͜ʖ ͡°)`, Undo, Close Tab).
- [x] **Profile M2 (Workbench & Security Lab — Red `#dc0000`)**:
  - G1–G6: Security page jump, network page jump, diagnostic toasts, docker inspection, SSH journal.
  - G7–G12: Network audit triggers, sandbox checks, snapshot states, and terminal clipboard shortcuts.
  - G13–G18: Fast forensics, lab triggers, and security monitoring actions.
- [x] **Profile M3 (Communications & Multimedia — Blue `#0000dc`)**:
  - G1–G6: Native `playerctl` integration (Play/Pause, Next, Prev, Vol+, Vol-, Media page jump).
  - G7–G12: Audio mute, mic toggle, screen lock shortcut (`Ctrl+Alt+L`), and communications triggers.
  - G13–G18: Multimedia presets and custom actions.
- [x] **Enhanced MR Recording**: On-the-fly macro sequence capture with MR LED feedback and LCD toast confirmation.
- [x] **M1–M3 & MR Evdev Keycode Alignment**: Fixed input event codes in `src/events.rs` to match Linux `hid-g15` driver standard (`0x2b3..=0x2b5` for `KEY_MACRO_PRESET1..3`, `0x2b0` for `KEY_MACRO_RECORD_START`).
- [x] **Target Guild Extraction Rig Binding**: Bound G13 key in `~/.config/g510s-drive/config.json` to `/home/john/dce-exports/scripts/export_target_guild.sh` with interactive terminal self-spawning support.

---

## Phase 4: Reactive Hardware Alerts & Audio Subsystem Integration
- [x] **Reactive Event-Driven RGB Alerts**:
  - Flash red on test failures, compiler errors, or security alert triggers (`g510ctl alert flash`).
  - Pulse cyan / yellow while AI agent or compilation is active (`g510ctl alert pulse`).
  - Smooth sinusoidal breathing animation with automatic return to active profile color.
- [x] **Hardware Microphone & Audio Mute Sync**:
  - Integrated PipeWire / PulseAudio synchronization for physical mute buttons and state querying (`g510ctl mute`).
  - LCD toast feedback (`MICROPHONE [MUTED]` / `[ACTIVE]`) and reactive amber alert flashes.
- [x] **Hardware Game-Mode Switch & Profile Security**:
  - Hardware electrical interlock for Windows/Super keys preserved on Interface 0.

---

## Phase 5: Extensible IPC Plugin Engine & Developer API
- [x] **Unix Domain Socket Engine (`/run/user/<uid>/g510d.sock`)**:
  - High-performance, non-blocking stream server embedded directly in native `g510d`.
  - Secure permissions (`0600`) restricted to active seat session.
  - JSON-Lines line-delimited request/response protocol with sub-millisecond round-trip latency.
- [x] **Dynamic Multi-Page LCD Carousel**:
  - External plugins register custom pages (`register_page`) with custom titles, 3 content rows, and progress/gauge bars (`0.0..100.0%`).
  - Seamless integration into physical hardware buttons L1 (Prev), L2 (Next), and L5 (Home).
  - Dynamic page scaling (carousel header updates automatically `[X/N:TITLE]`).
  - Clean unregistration (`unregister_page`) on plugin exit without leaving orphaned slots.
- [x] **IPC Event & Alert Routing**:
  - Modal toast overlay dispatching (`toast`) from any background process or CLI script.
  - Reactive RGB hardware alerts (`alert`) with flash/pulse animations and baseline restoration.
  - Carousel page switching (`set_page`) and daemon status queries (`get_status`, `list_pages`).
- [x] **CLI Tooling (`g510ctl plugin`)**:
  - Full CLI management commands: `ping`, `register`, `update`, `unregister`, `list`.
  - Automatic fallback between live IPC socket and local state files.
- [x] **Developer Documentation & Reference Plugins**:
  - Complete API specification and LCD layout guide in `docs/PLUGINS.md`.
  - Reference Python disk monitoring daemon in `examples/plugins/disk_monitor.py`.
  - Reference Shell/Bash live clock & uptime ticker in `examples/plugins/clock_ticker.sh`.
- [x] **Visibility-Based Idle Throttling**: Extended dynamic plugins (`hax_cockpit.py`, `qihse_mesh.py`, `g502_deck.py`) with `is_visible()` gating. When their carousel page is off-screen, expensive `/proc` traversals, remote peer socket probes, and D-Bus calls are halted, dropping idle CPU consumption to near-zero.

---

## Phase 6: Interactive Terminal User Interface (TUI)
- [x] **Terminal UI Architecture (`ratatui` + `crossterm`)**:
  - Embedded into `g510ctl tui` and standalone binary `g510tui`.
  - Non-blocking event loop with clean alternate screen and raw mode lifecycle management.
- [x] **Lighting & RGB Configuration Tab**:
  - Live color presets (Dev Green, Security Red, Media Blue, Amber, Cyan, Purple, Yellow, White, Off).
  - Real-time brightness slider with visual gauge bar (0–255).
  - Target mode selection (Live sysfs vs. USB Power-on reset).
  - Reactive alert test buttons (Flash 3x, Breathing Pulse).
- [x] **Macro Orchestration Tab**:
  - Profile switcher (M1 Dev, M2 SecLab, M3 Media).
  - Full G1–G18 macro assignment viewer.
  - Interactive Action Preset Picker modal dialog (Terminal, Git, Cargo, Chords, Media, LCD, Unassign).
  - Profile theme RGB color assignment and direct config save/reload (`~/.config/g510s-drive/config.json`).
- [x] **LCD & IPC Applets Tab**:
  - Built-in carousel page switcher (SYS, NET, SEC, MEDIA, AGENT).
  - Dynamic IPC plugins inspector.
  - Instant LCD toast dispatch and IPC ping probe.
- [x] **Audio & Hardware Diagnostics Tab**:
  - PipeWire / PulseAudio microphone and speaker mute status and toggles.
  - Daemon health status (PID, socket path, version).
  - Device nodes verification (`/dev/g510-lcd`, `/dev/input/event*`).

---

## Phase 7: Packaging, Desktop Integration & System Installer
- [x] **Bundled Source Logo Asset**: Copied `/home/john/Pictures/G410S.png` into repository assets (`assets/G410S.png` and `assets/icons/g510s.png`).
- [x] **Multi-Resolution Icon Generation**: Built `tools/generate-icons.py` generating full XDG hicolor icon suites (16×16, 24×24, 32×32, 48×48, 64×64, 128×128, 256×256, 512×512 PNGs) and multi-frame `favicon.ico` (16, 32, 48, 64).
- [x] **Start Menu Desktop Entry**: Authored and validated `assets/g510tui.desktop` (`Logitech G510s Control Suite`) registered under Settings/HardwareSettings with `Terminal=true` to launch the interactive TUI directly from KDE Plasma Kickoff / GNOME / XFCE menus.
- [x] **All-in-One Automated Installer (`install.sh`)**:
  - Full system installation with automatic root/sudo elevation and user-space mode (`--user`).
  - Cargo release compilation preserving active user PATH and cache ownership.
  - Deployment of binaries to `/usr/local/bin/` (`g510d`, `g510ctl`, `g510tui`).
  - Deployment of udev rules and systemd service `g510-status.service` with automatic user detection and enablement.
  - XDG desktop and icon database cache synchronization (`update-desktop-database`, `gtk-update-icon-cache`, `kbuildsycoca6`).
  - Full clean uninstall routine (`./install.sh --uninstall`) leaving zero residue.
- [x] **Standard Debian (.deb) Package Builder (`tools/build-deb.sh` & `./install.sh --deb`)**:
  - Reproducible FHS package builder assembling stripped binaries, udev rules, system/user systemd service units, desktop files, multi-resolution icons, troff man pages (`g510d.1`, `g510ctl.1`, `g510tui.1`), copyright, and changelog.
  - Automated SHA256 checksum generation in `dist/`.
  - Zero Lintian errors (`lintian dist/*.deb`).
  - Verified via live `dpkg -i` on Debian 13 with automated postinst/prerm/postrm hooks.
- [x] **Automated GitHub Release Publishing (`--release`)**:
  - Built-in GitHub CLI (`gh release create`) publishing pipeline to upload release `.deb` packages and SHA256 checksums to GitHub with auto-generated release notes.

---

## Phase 8: Consumer-Ready Rebrand & Logitech G510 Control Deck
- [x] **Rebrand Suite Identity**: Adopted **Logitech G510 Control Deck** (`G510-Deck` / `g510deck`) as the primary application name.
- [x] **Control Deck Binary & Aliases**: Added `g510deck` standalone binary and `g510ctl deck` command, maintaining full backwards compatibility with `g510tui`.
- [x] **Desktop Integration & Assets**: Generated `g510deck.desktop` Start Menu launcher, `g510deck.png` multi-resolution icon assets (16×16 to 512×512), and `g510deck.1.gz` troff manual page.
- [x] **Debian Package Overhaul**: Updated Debian packaging to build `g510-deck_0.2.0_amd64.deb` with `Provides: g510s-drive`, `Replaces: g510s-drive`, and `Conflicts: g510s-drive` for seamless drop-in upgrades.
- [x] **Consumer-Friendly Documentation**: Rewrote `README.md` to remove AI buzzwords, featuring ASCII terminal mockups, 30-second install guide, physical button cheat sheets, and FAQ.
- [x] **GitHub Release v0.2.0 Assets**: Uploaded `g510-deck_0.2.0_amd64.deb` and SHA256 checksums to GitHub Release `v0.2.0`.

---

## Phase 9: AI Agent Ecosystem & Hax Multi-Agent Cockpit
- [x] **Multi-Tier Agent Telemetry (`hax_cockpit.py`)**: Real-time tracking of parent orchestrator (`vidoc-1`), child subagents (`agy`), and active process counts via zero-fork `/proc` scanning.
- [x] **Round-Robin Account Pool & Rotation**: Monitored Google/Agy credential pool (`~/.config/hax/agy-accounts/`), distinguishing between orchestrator tokens, subagent execution, and 429 account failover.
- [x] **LCD Dynamic Carousel Applet**: 160×43 GamePanel screen showing orchestrator/subagent status, context tokens (`Ctx: XXk`), and model context window fill gauge bar.
- [x] **Smart Hardware Alerts**: Targeted amber pulses for round-robin 429 rotation, magenta flashes for filter rephrasing, and green flashes for task completion.
- [x] **Dynamic Profile Color Restoration**: Updated `g510d` alert engine to resolve the live sysfs profile indicator LED (`macro_preset1-3`) ensuring RGB alerts always restore the active profile color (Red on M2).
- [x] **Physical LCD Softkey Action Routing (L3/L4)**: Mapped physical buttons L3 and L4 in `g510d` to write atomic IPC key event payloads (`/run/user/1000/g510-key-event.json`), enabling applet drilldown (L3 cycles Overview, Subagents, Account Pool) and interactive task abort (L4 sends `SIGTERM` to active subagent PID).
- [x] **QIHSE Cluster Mesh & Redis Store Tracker (`qihse_mesh.py`)**: Distributed cluster monitoring applet probing Node 5 (`730xd:7115` sub-millisecond RTT), Node 1 (`t320:7101`), and local node Redis key counts (`127.0.0.1:6401` DBSIZE gauge) with automated `g510-qihse-mesh.service` systemd unit.

---

## Phase 10: Logitech G-Series Peripheral Ecosystem & G502 HERO Companion
- [x] **Logitech G502 HERO Mouse Driver & Daemon Integration**: Enabled kernel HID++ 2.0 introspection via `ratbagd` and `piper`, exposing DPI stages (100–25,600 DPI), polling rate (125–1000Hz), 11 button remapping, and dual RGB lighting zones.
- [x] **Real-Time Keyboard & Mouse RGB Synchronization**: Created sysfs `multi_intensity` monitor linking G510s keyboard profile colors (M1 Green, M2 Red, M3 Blue) directly to the G502 HERO LEDs (Palm Logo and DPI indicator bars).
- [x] **G502 HERO GamePanel LCD Companion (`g502_deck.py`)**: Dedicated 160×43 GamePanel carousel applet showing active DPI, report rate, onboard profile, resolution stage, and synced RGB hex indicator with proportional gauge bar.
- [x] **Physical LCD Softkey Action Routing for Mouse (L3/L4)**: Softkey L3 cycles mouse DPI resolution stages (with instant G510 on-screen toast feedback); Softkey L4 cycles onboard hardware profiles across mouse EEPROM memory slots.
- [x] **Multi-Applet Softkey Isolation**: Updated `hax_cockpit.py` and `g502_deck.py` with `resolve_my_page()` to prevent cross-applet softkey collisions when navigating between pages.
- [x] **Automated Systemd User Service (`g510-g502-deck.service`)**: Packaged unit template in `assets/g510-g502-deck.service.in` and enabled live user service.
- [x] **Reboot Settings & Hardware State Restoration (Keyboard RGB, Power-on Reset & G502 Flash)**:
  - Persisted `active_profile` (M2 Red) and profile RGB mappings in `~/.config/g510s-drive/config.json`.
  - Kept hardware `g15::power_on_backlight_val` synchronized with active profile color so keyboard powers on in red across reboots.
  - Enabled persistent G502 EEPROM flash writes (`persist=True`) in `g502ctl` and `g502_deck.py` for both lighting zones and DPI non-volatile indicator state.
- [x] **Dual-Layer 1-Minute Daemon & Hardware Watchdog**:
  - Systemd native watchdog (`WatchdogSec=60s`) driven by `sd_notify("WATCHDOG=1")` heartbeat from `g510d` render loop.
  - Independent external 1-minute systemd timer (`g510-watchdog.timer` + `g510-watchdog.service`) executing `g510-watchdog` health probes to detect and recover stalled IPC or disconnected USB nodes.
- [x] **Consumer Control Exclusive Grab & Volume Roller Anti-Flutter Shield**:
  - Exclusive kernel grab (`EVIOCGRAB`) on `/dev/input/event*` (dedicated Consumer Control interface only; excludes primary typing keyboard nodes advertising `KEY_A`, `KEY_ENTER`, or `KEY_SPACE`).
  - Anti-flutter filter suppressing mechanical quadrature contact chatter, rapid reversal spikes (<120ms), and rate limiting volume steps.
  - Passthrough of media keys (Play/Pause, Prev, Next, Stop, Mute) to virtual uinput.
  - Configurable `disable_volume_roller` kill-switch option in `config.json`.

---

## Phase 11: Native C++ Backend Merge & User-Session Service (2026-12-17)
- [x] **C++ Backend Port**: Ported the Rust `g510d` daemon (LCD framebuffer/render/transport, telemetry pages, sysfs LEDs/alerts, audio mute, evdev G-key and consumer-control threads, macro engine/uinput, JSON-lines IPC server, file IPC fallbacks and watchdog notify) into `deck-cpp/src/backend/`.
- [x] **Single C++ Binary**: `g510deck-cpp --service` runs the headless backend; the default mode remains the FTXUI control deck. Added `deck-cpp/src/backend/backend_selftest.cpp` plus CMake build targets and socket-path fallback parity with plugins.
- [x] **User-Session Backend Service**: Added `assets/g510-status.user.service` (disabled by default, `ExecStart=g510deck-cpp --service --interval 1.0`, `G510_SOCKET=/tmp/g510d.sock`) and `Wants=`/ordering from `g510deck-watchdog.service`. `install.sh` and `tools/build-deb.sh` retire system `g510-status.service` and `g510-watchdog.timer` instead of enabling them; Rust `g510d` remains a compatibility fallback.
- [x] **Peripheral Shortcut Cleanup**: G6 is bound to ARXANT Terminal in M1/M2/M3 in the workstation config; the G502 thumb/F13 terminal launch was removed and `g510-thumb-launch.service` is installed disabled/opt-in. Documentation notes that users should rebind G6 to their own terminal.
- [x] **Documentation Refresh**: Updated `README.md`, `docs/KEYBOARD-CONTROLS.md`, `docs/PLUGINS.md`, G502 status docs, and packaging comments for the C++ backend, socket resolution, and G6 rebinding guidance.
- [x] **Consumer Control Grab Safeguard (2026-12-18)**: Updated `find_consumer_device()` (`deck-cpp/src/backend/events.cpp`) and `is_g510_consumer_device()` (`src/events.rs`) to reject evdev nodes advertising `KEY_A`, `KEY_ENTER`, or `KEY_SPACE` so `EVIOCGRAB` targets only the dedicated Consumer Control interface and never swallows primary typing input; documented verification in `README.md` and `docs/KEYBOARD-CONTROLS.md`.

---

## Phase 12: G502 Guarded Profile-2 Enablement (2026-12-18)
- [x] **New Guarded Verbs**: Added `g502ctl enable-spare-profile NEW_DIRECTORY --authorized-write-restore`, `disable-spare-profile NEW_DIRECTORY --authorized-write-restore` (same fresh-backup, live directory equality, one-flag+CRC image, readback and automatic restore; refuses to disable the last enabled profile), and `copy-binding-to-spare NEW_DIRECTORY SLOT --authorized-write-restore` (copy one active-profile button binding onto the inactive spare).
- [x] **Directory Unit Tests**: Captured page-0 vector reproduces CRC `0x1b6f` and planned `0xd96a` with exactly `[6, 253, 254]` changed; corrupt/already-enabled/already-disabled/last-enabled directories are refused; enable-then-disable reproduces the original bytes; `crc_ccitt` exported from `src/g502/profile.rs`.
- [x] **Applied & Verified**: Directory slot 2 enabled (page 0 sha256 `45ce82…`), page 2 thumb binding changed from DPI-shift to F13 `[80, 02, 00, 68]` (sha256 `8196d6…`), backup parses as 2 enabled profiles, only pages 0/2 changed, ROM and other pages identical, active profile still page 1.
- [x] **Docs & Evidence**: README and `docs/G502-DRIVER.md` updated; backups/verification retained in `~/.local/state/hax/artifacts/g502-profile-enable-20261218-070035/`.
