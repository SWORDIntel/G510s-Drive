# Control Map — G510s Keyboard & G502 HERO Mouse

Snapshot of the live workstation bindings (2026-12-18). The source of truth is always
`~/.config/g510s-drive/config.json` for the keyboard and the verified onboard profile backup for
the mouse (`g502ctl show-backup <backup>`); update this diagram when either changes.

## High-level flow

```mermaid
flowchart LR
  subgraph KB["G510s keyboard (host-driven)"]
    M1["M1 key"] --> PM1["Macro profile M1<br/>RGB #dc0000"]
    M2["M2 key"] --> PM2["Macro profile M2<br/>RGB #3daee9"]
    M3["M3 key"] --> PM3["Macro profile M3<br/>RGB #0000dc"]
    MR["MR key"] --> REC["Arm / assign recording key"]
    L1["L1"] --> PREV["LCD page previous"]
    L2["L2"] --> NEXT["LCD page next"]
    L3["L3"] --> EVENT["Write g510-key-event.json"]
    L4["L4"] --> EVENT
    L5["L5"] --> HOME["LCD page 1 (SYSTEM)"]
    GKEYS["G1–G18<br/>(profile map below)"] --> ENGINE["g510deck-cpp --service<br/>macro engine"]
    PM1 --> ENGINE
    PM2 --> ENGINE
    PM3 --> ENGINE
    ENGINE --> ACTIONS["exec / keys / recorded action"]
    VOL["Volume roller + media keys"] --> RELAY["consumer-control relay<br/>(EVIOCGRAB + uinput)"]
  end

  subgraph G502["G502 HERO (onboard firmware profiles)"]
    P1["Profile 1 · page 1 · ACTIVE<br/>DPI 800/1600/2400 · 1 ms"] --> BTN["11 physical buttons"]
    P2["Profile 2 · page 2 · enabled<br/>DPI 400/800/1600/2400 · 1 ms"] --> BTN
    BTN --> OUT["Mouse buttons 1–5 / F13 /<br/>DPI prev-next / profile cycle / tilt"]
  end

  F13["Thumb / DPI-shift button → F13"] --> XB["xbindkeys (X11 keycode 191)"]
  XB -->|"Control+Shift + F13"| VOICE["Toggle voice transcription"]
  XB -->|"bare F13"| UNBOUND["Unbound"]
```

The G510 `M1`/`M2`/`M3` keys switch only the **keyboard** macro profile. The G502 `profile`
button cycles the mouse's own enabled onboard profiles; the two systems are independent.

## G510s keyboard

Active keyboard profile at capture: **M1** (red, `#dc0000`). M2 is blue (`#3daee9`), M3 dark blue
(`#0000dc`). Every profile defines all 18 G-keys. `special_actions` is `{}`.

| Key | M1 | M2 | M3 |
| --- | --- | --- | --- |
| **G1** | `exec`: region screenshot (`xfce4-screenshooter --region`) + log | `exec`: launch control deck (`g510-launch-deck`) | `exec`: launch control deck |
| **G2** | `exec`: full-screen screenshot (`spectacle --current` → `G2_*.png`) | `exec`: launch control deck | `exec`: launch control deck |
| **G3** | `exec`: active-window screenshot (`spectacle --activewindow` → `G3_*.png`) | `exec`: toast `SECURITY LAB` / `Running Diagnostics` | `exec`: `playerctl previous` |
| **G4** | `exec`: `git status` | `exec`: `docker ps` | `exec`: `playerctl volume 0.05+` |
| **G5** | `exec`: `git diff --stat` | `exec`: `journalctl -u ssh -n 10` | `exec`: `playerctl volume 0.05-` |
| **G6** | `exec`: **Launch ARXANT Terminal** (`arxant-terminal-launcher launch`) | same | same |
| **G7** | `exec`: `cargo check` | `exec`: `g510ctl page 1` | `exec`: toast `MUTED` / `Audio Toggle` |
| **G8** | `exec`: `cargo test` | `exec`: toast `SANDBOX CHECK` / `VMs Verified` | `exec`: toast `MIC MUTED` / `Mic Toggle` |
| **G9** | `exec`: `cargo build --release` | `exec`: toast `SNAPSHOT` / `State Saved` | `keys`: Ctrl+Alt+L |
| **G10** | `keys`: Ctrl+L | `keys`: Ctrl+C | `exec`: toast `COMM M3` / `G10 Trigger` |
| **G11** | `exec`: toast `DEV PROFILE` / `M1 Active` | `keys`: Ctrl+V | `exec`: toast `COMM M3` / `G11 Trigger` |
| **G12** | `exec`: `g510ctl page 5` | `keys`: Ctrl+L | `exec`: toast `COMM M3` / `G12 Trigger` |
| **G13** | `exec`: Discord Guild Exporter terminal (`xfce4-terminal … export_target_guild.sh`) | same | same |
| **G14** | `keys`: Ctrl+V | `exec`: toast `LAB M2` / `G14 Trigger` | `exec`: toast `COMM M3` / `G14 Trigger` |
| **G15** | `keys`: Ctrl+F | `exec`: toast `LAB M2` / `G15 Trigger` | `exec`: toast `COMM M3` / `G15 Trigger` |
| **G16** | `exec`: type `( ͡° ͜ʖ ͡°)` + Enter (`g510-type`) | same | same |
| **G17** | `exec`: type `( ͡° ͜ʖ ͡°)` ×3 + Enter (`g510-type --repeat 3`) | same | same |
| **G18** | `exec`: type nested Lenny `( ͡°( ͡° ͜ʖ( ͡° ͜ʖ ͡°)ʖ ͡°) ͡°)` + Enter | same | same |

Toast text is shown on the G510 LCD (`\n` = line break). `exec` actions run as the owner; macros
G1–G3 in M1 log to `~/.local/state/g510-artifacts/g1-selector.log`.

### Keyboard non-G controls

| Control | Behaviour |
| --- | --- |
| **M1 / M2 / M3** | Switch active keyboard macro profile; update profile LED, backlight theme and LCD toast. |
| **MR** | Toggle macro-recording mode: arms recording, then the next G1–G18 press becomes the target assignment (`Saved G…`); toggling again clears. |
| **L1 / L2** | Carousel previous / next page (`◄` / `►` LCD toast with page number/name). |
| **L3 / L4** | Write `{"key":"L3"|"L4","page":<active page+1>,"ts":<unix time>}` to `/run/user/<uid>/g510-key-event.json`; log to stderr. |
| **L5** | Return to page 1 (SYSTEM) with `HOME [1/<total>]` toast. |
| **Volume roller / media keys** | Grabbed by the `g510deck-cpp --service` consumer thread; volume down/up are debounced and re-emitted through `/dev/uinput`, other media keys pass through. |

## G502 HERO mouse

Onboard profiles enabled in the mouse directory: **page 1** (slot 1) and **page 2** (slot 2);
slots 3–5 are disabled. Both enabled profiles have identical **Normal** bindings and all
**Alternate** bindings disabled (`[ff, ff, ff, ff]`).

```mermaid
flowchart TB
  subgraph PHYS["G502 HERO physical buttons"]
    L["Left click"] --> S1["slot 1 · [80 01 00 01]"]
    R["Right click"] --> S2["slot 2 · [80 01 00 02]"]
    M["Middle click (wheel press)"] --> S3["slot 3 · [80 01 00 04]"]
    BK["Back (thumb side)"] --> S4["slot 4 · [80 01 00 08]"]
    FW["Forward (thumb side)"] --> S5["slot 5 · [80 01 00 10]"]
    TH["Thumb DPI-shift / sniper"] --> S6["slot 6 · [80 02 00 68] → F13"]
    DD["DPI previous / down"] --> S7["slot 7 · [90 04 ff ff]"]
    DU["DPI next / up"] --> S8["slot 8 · [90 03 ff ff]"]
    PR["Profile cycle"] --> S9["slot 9 · [90 0a ff ff]"]
    TR["Wheel tilt right"] --> S10["slot 10 · [90 02 ff ff]"]
    TL["Wheel tilt left"] --> S11["slot 11 · [90 01 ff ff]"]
  end
  S6 --> F13["F13 · HID usage 0x68<br/>Linux KEY_F13=183 · X11 keycode 191"]
  F13 --> XB["xbindkeys: Control+Shift+F13 → voice toggle<br/>bare F13 unbound"]
```

### Normal binding slots (identical on profiles 1 and 2)

| Slot | Physical control | Binding bytes | Meaning |
| --- | --- | --- | --- |
| 1 | Left click | `80 01 00 01` | HID mouse button 1 (left click) |
| 2 | Right click | `80 01 00 02` | HID mouse button 2 (right click) |
| 3 | Middle click (wheel press) | `80 01 00 04` | HID mouse button 3 (middle click) |
| 4 | Back (thumb side) | `80 01 00 08` | HID mouse button 4 (back / `BTN_SIDE`) |
| 5 | Forward (thumb side) | `80 01 00 10` | HID mouse button 5 (forward / `BTN_EXTRA`) |
| 6 | Thumb DPI-shift / sniper button | `80 02 00 68` | Keyboard F13 (usage `0x68`) — voice-hotkey key |
| 7 | DPI previous / down button | `90 04 ff ff` | Special `0x04` = `PREV_DPI` |
| 8 | DPI next / up button | `90 03 ff ff` | Special `0x03` = `NEXT_DPI` |
| 9 | Profile button | `90 0a ff ff` | Special `0x0a` = `CYCLE_PROFILE` |
| 10 | Wheel tilt right | `90 02 ff ff` | Special `0x02` = `TILT_RIGHT` |
| 11 | Wheel tilt left | `90 01 ff ff` | Special `0x01` = `TILT_LEFT` |

Slot numbering is 1-based as printed by `g502ctl show-backup` and `Profile::binding`; the
`g502ctl copy-binding-to-spare` CLI argument is the zero-based index (slot 6 → argument `5`,
byte offset 52).

### Mouse profile slots

| Directory slot | Page | State | Report rate | DPI stages (stored) | Stored default / shifted | Thumb (slot 6) |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 1 | **enabled, active** | 1 ms | 800, 1600, 2400, 0, 0 | index 1 (1600) / index 1 (1600) | F13 `[80 02 00 68]` |
| 2 | 2 | **enabled** | 1 ms | 400, 800, 1600, 2400, 0 | index 2 (1600) / index 0 (400) | F13 `[80 02 00 68]` |
| 3 | 3 | disabled | 2 ms | 400, 800, 1600, 2400, 3200 | index 0 / index 0 | `[90 07 ff ff]` (`SHIFT_DPI`) |
| 4 | 4 | disabled | — | raw CRC-valid sector (typed parser: invalid DPI index 255) | — | — |
| 5 | 5 | disabled | — | raw CRC-valid sector (typed parser: invalid DPI index 255) | — | — |

Live state at capture: onboard mode 1, active page 1, report interval 1 ms, sensor DPI 2400
(default 1000). Profile 3's `[90 04 ff 06]` and `[90 03 ff 19]` encode `PREV_DPI`/`NEXT_DPI` with
the parameter byte used for the target stage.

## F13 in one paragraph

The G502's thumb DPI-shift/sniper button is bound in its onboard profiles to emit **F13**, a
function key most keyboards lack. `F13` is HID keyboard usage `0x68`, Linux `KEY_F13` (evdev code
183) and, through the desktop keymap, X11 keycode 191. `~/.config/hax/xbindkeysrc` maps
`Control+Shift + c:191` to the local voice-transcription toggle; bare `c:191` is intentionally
unbound. (The ARXANT Terminal launch moved from the old bare-F13/thumb binding to **G6** on the
G510 keyboard; see the G6 row above.) `g510-thumb-launch.service` remains installed but disabled
with an empty `COMMAND`.
