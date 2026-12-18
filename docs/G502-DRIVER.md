# G502 HERO driver status

> Current button/profile map: [CONTROLS-DIAGRAM.md](CONTROLS-DIAGRAM.md).

`g502ctl` is the Linux hidraw/HID++ userspace control path for the wired G502 HERO/SE HERO
(`046d:c08b`). The kernel remains responsible for normal pointer input. Discovery selects the
vendor HID++ interface, not the boot mouse. The experimental `g502d` owner serializes live HID++
requests behind a private `/run/user/$UID/g502d.sock` (0600), reconnects on failed transactions,
and registers the `g502_hero` page with the existing G510 IPC. It does not launch or replace the
F13 desktop binding. **The installed ratbagd and Python deck services are active; g502d is
inactive and disabled.** A first full-owner trial on 2026-12-17 failed RGB sync with HID++ error
`0x02` from an unnecessary `0x1300` function-5 DPI-indicator state write and was rolled back.
Later bounded trials skipped that write when the indicator was already ON; both zones then accepted
RAM-only RGB with readback. An actual OFF-to-ON indicator write remains unverified. The G510 LCD
owner uses `G510_SOCKET=/tmp/g510d.sock`.
Standalone `g502ctl` read/backup commands refuse the HID++ endpoint while the owner holds its lock.

## Current G510 integration state (2026-12-17)

The G510 backend is now the C++ `g510deck-cpp --service` running in the user session as
`g510-status.service` (pulled in on demand by `g510deck-watchdog.service`) with
`G510_SOCKET=/tmp/g510d.sock`. Legacy system `g510-status.service` and `g510-watchdog.timer` are
disabled; Rust `g510d` remains installed only as a compatibility fallback and is not running.
G6 launches ARXANT Terminal in profiles M1/M2/M3 via `~/.config/g510s-drive/config.json`. The
G502 thumb/F13 terminal launch is unbound: bare `c:191` was removed from
`~/.config/hax/xbindkeysrc` (Ctrl+Shift still toggles voice), `g510-thumb-launch.service` is
disabled, and `~/.config/g510/g502-thumb-launch.conf` has an empty `COMMAND`. Rebind G6 to your
own terminal in your config. The validation run logs below are retained as history; service
ownership was not changed by the profile edits (`g502d` disabled/inactive, and
`ratbagd.service` / `g510-g502-deck.service` were inactive during the writes).

## Onboard profile 2 enablement (2026-12-18)

The profile directory (writable page 0) originally enabled only page 1; page 2 existed with a
valid CRC but its enabled flag was 0. Two new guarded verbs were added to `g502ctl`:

- `g502ctl enable-spare-profile NEW_DIRECTORY --authorized-write-restore` takes a fresh backup,
  verifies the live directory is byte-identical to it, builds an image that changes only the
  disabled slot's flag and the CRC (`1b6f -> d96a`; sha256 `d53356... -> 45ce82...`), writes
  page 0 through `write_writable_sector_unchecked` (the only page-0 writer; the generic guard
  still refuses page 0), reads back, and restores the original directory automatically if the
  readback differs. Unit tests cover the exact captured directory vector, the one-flag+CRC delta,
  and refusal of corrupt or already-enabled directories.
- `g502ctl disable-spare-profile NEW_DIRECTORY --authorized-write-restore` reverses that flag
  through the same guarded page-0 path (fresh backup, byte-identical live directory, exact
  one-flag+CRC delta, readback, automatic restore) and refuses to disable the last enabled
  profile. Unit tests prove enable-then-disable reproduces the original directory byte-for-byte.
- `g502ctl copy-binding-to-spare NEW_DIRECTORY SLOT --authorized-write-restore` uses the normal
  page-!=0 guarded path to copy one `BindingLayer::Normal` slot from the active profile onto the
  spare page. Slot is the zero-based binding index (index 5 = byte offset 52, displayed as
  `Normal binding slot 6` by `show-backup`). It verifies the delta is exactly the 4 binding bytes
  plus the 2 CRC bytes, writes, reads back, and restores on mismatch.

Applied result: directory page 0 now has `00 02 01` (slot 2 enabled, page 2 active-capable);
both pages carry F13 `[80, 02, 00, 68]` on that binding (page 2 previously had DPI-shift
`[90, 07, ff, ff]`). Independent post-write backup: live page 0 sha256 `45ce82...` matches the
planned image, page 2 sha256 `8196d6...` matches two independent computations, `inspect-backup`
reports **2 enabled writable profiles**, and only writable pages 0 and 2 differ from the
pre-write backup while ROM and all other pages are identical. Live state remained onboard mode 1,
active page 1, report interval 1 ms (DPI 2400/default 1000 was already the pre-existing state).

Caveat: the on-mouse profile switch can now select profile 2; its DPI table is
`[400, 800, 1600, 2400, 0]` (default index 2, unlike page 1's default index 0). Slot 2 can be
toggled back off with `g502ctl disable-spare-profile NEW_DIRECTORY --authorized-write-restore`
(same guards; it refuses to disable the last enabled profile and reproduces the original
directory byte-for-byte per unit test). The original directory and page 2 images are preserved
in the fresh pre-write backup. Evidence: durable artifacts
`~/.local/state/hax/artifacts/g502-profile-enable-20261218-070035/` (`preflight-readonly/`,
`enable-run/`, `post-verify/`, `binding-run/`, `final-verify/`).

```sh
g502ctl probe                 # HID++ version and feature IDs with runtime indexes
g502ctl info                  # firmware/identity, geometry, buttons, DPI/rate capability
g502ctl status                # current onboard mode/page, sensor DPI and report interval
g502ctl backup NEW_DIRECTORY # read-only writable and ROM sector export
g502ctl inspect-backup DIR  # offline hash/CRC/directory and referenced macro inspection
g502ctl show-backup DIR     # offline DPI stages, raw binding layers and LED effect bytes
g502ctl compare-backup DIR  # read-only identity, geometry and sector equality check
g502ctl input-info          # discover current pointer and F13 keyboard evdev endpoints
g502ctl observe-f13         # wait for one F13 transition; does not grab or trigger an action
g502ctl observe-buttons     # one BTN press/release or F13 transition, at most 10 seconds
```

For an explicitly coordinated hardware validation only:

```sh
g502ctl test-spare-profile NEW_DIRECTORY --authorized-write-restore
g502ctl restore-spare-profile TEST_DIRECTORY --authorized-write-restore # recovery only
```

The test creates a fresh full backup, verifies current identity and all sectors, then changes only
disabled writable page 2's unused DPI slot 1 from 800 to 850. It reads back the test sector,
restores the original 255 bytes, and compares all sectors and active mode/DPI/rate. The profile is
never activated. Its backup retains `planned-page-02.bin`, a preflight record, `write-started`, and
a completion result. If restoration cannot be verified, keep other clients stopped; the recovery
command accepts only this identity-bearing test backup with an incomplete result and refuses changed
other sectors. Both commands fail closed before a write if either known service is active or its
state cannot be confirmed inactive. This check is not an exclusive HID++ lock and cannot exclude
unknown clients; coordinate ownership before running any persistent write.

On 2026-12-16, one authorized test passed with both clients temporarily stopped: disabled page 2's
DPI slot 1 was written as 850, acknowledged, read back, restored to 800 and read back again.
The 16 writable and six ROM sectors matched the fresh backup before the write, after restoration,
and after ratbagd and the LED plugin restarted. Onboard mode 1/page 1, 1600 DPI and 1 ms remained
unchanged. The keyboard evdev endpoint was rediscovered; a physical F13 press was not tested.
The retained backup and result are under
`~/.local/state/hax/artifacts/g502-driver-2026-12-16/rust-spare-write-restore-run1/`, with the
captured command log alongside it as `rust-spare-write-restore-run1.log`. This validates that one
bounded sector write/restore, not general-purpose writes or arbitrary interruption recovery.

`backup` refuses an existing directory, creates a private (0700) directory, writes 0600 sector
files, and writes a SHA-256 manifest **last**. If a read fails, the partial directory has no
completion manifest; retain it for diagnosis but do not treat it as a complete restore image. It
reads writable pages `0..sector_count` and ROM directory plus `rom_profile_count` pages using
16-byte HID++ blocks, including the overlapping final block; each page must match an immediate
second read pass. The manifest has `pages` and `rom_pages` maps; each writable page records
`erased` and `crc_valid` (null on erased pages). For format-2 255-byte sectors it also records
`directory_integrity` for both banks. A completed raw export is not a validated restore image:
check those fields and establish a restoration procedure before considering a device write. The
command does not change modes, profiles, button mapping, LEDs or flash.

The format-2 profile codec preserves opaque bytes and checks CRC-16/CCITT-FALSE. Its
`ready_to_write` operation checks the checksum only. The separate offline
`validate_settings_delta` gate checks the original/proposed CRCs, only permits DPI/rate bytes and
CRC to change, and checks selected DPI slots and settings against supplied capabilities. Unused DPI
slots may be zero. Neither gate establishes live identity, exclusive ownership or a sector-write/
rollback sequence. Only the explicitly authorized one-shot spare-profile write/restore test above
is exposed; there is no general-purpose persistent editor. A fresh backup, validated settings, a
verified restore procedure and exclusive coordination with ratbagd and the existing G502 LCD plugin
are prerequisites to extending persistent writes. Do not use an old sector dump as the current
restore image.

`inspect-backup` works offline: it verifies every captured sector's size, SHA-256, writable erasure
and CRC metadata, both profile directories and CRC of enabled writable profiles. ROM page 0
contains firmware metadata in its tail, not a writable-sector CRC. For each macro
binding in an enabled writable profile, it decodes known format-1 steps with page/offset, CRC and
cycle bounds. Unknown opcodes or corrupt referenced sectors fail rather than inventing actions.
The current active profile has no macro bindings; no actual device macro has been decoded. This
inspection does not validate settings against current live capabilities or establish a restore path.
`show-backup` first verifies the same manifest and sector integrity, then prints all directory
profiles' DPI stages, report interval, UTF-16 name, raw normal/alternate binding slots and raw
LED records. CRC-valid disabled sectors with unsupported typed indexes remain labeled raw rather
than being misinterpreted. Binding bytes are opaque, not inferred actions.

`compare-backup` first verifies the backup offline, then checks its recorded unit/model identity,
firmware, protocol and geometry against the connected mouse. It double-reads each live writable
and ROM sector and requires byte-for-byte equality with the captured sectors. It only performs
HID++ reads; equality during this comparison is not authorization to write or proof of rollback
safety. The sector count is derived from the validated manifest, not assumed to be 22 on other
devices.

The existing F13 thumb-key X11 binding remains a separate desktop integration. `observe-f13`
reads the keyboard evdev endpoint without a grab, waits for one F13 press/repeat/release and exits;
it does not launch or bind anything. `input-info` independently lists any available G502 pointer
(`046d:c08b` with BTN_LEFT) and F13 keyboard endpoints, without waiting for a physical press.
`observe-buttons` passively reads both evdev nodes without EVIOCGRAB, reports one pointer BTN_*
press/release or separately identified keyboard F13 transition, and exits after at most 10 seconds
without an event. Disconnected nodes are rediscovered independently; event numbers are not cached.
A passive live observation returned `pointer BTN_LEFT: Press` without a grab. This is not a complete
physical-button monitor: onboard DPI/profile actions and some button mappings may generate no evdev
key transition. No HID++ spy, uinput, service or action invocation is involved.
`info` reads HID++ 0x0003 identity/firmware data, plus each LED zone's current effect and bounded
advertised effect descriptors; new backups record identity with the profile geometry. Live read-only
enumeration found four descriptors in each of two zones on the tested firmware. If the selected
profile does not advertise F13, F13-only discovery fails without changing the profile; pointer
discovery remains independent.
Physical button spy `0x8110` is advertised on the tested mouse, but its start/stop operations are
not invoked here. The Rust owner exposes `g502ctl owner status`, `owner set-dpi DPI`,
`owner set-rate MS`, `owner set-rgb '#RRGGBB'`, `owner cycle-dpi` and `owner cycle-profile` over its
Unix socket. Configuration requests, G510 LCD updates, L3/L4 actions and keyboard-color sync all
use one `Device` and one serialized HID++ path. Only the two-zone fixed-RGB effect is selected;
this is RAM-only, with readback and no profile commit. The `0x1300` DPI indicator is explicitly
software-owned without persistence. On reconnect the device and feature indexes are rediscovered;
failed operations are reported rather than blindly repeated. L4 selects only enabled writable
profiles with identical normal and alternate button bindings, verifies the active page, and never
writes a sector; when only one enabled profile exists, there is no different safe target.
L3 uses enabled nonzero DPI stages and a temporary sensor-DPI setter. For any single-stage profile
it preserves the old plugin's standard-step DPI cycle (400/800/1200/1600/2400/3200/6400), filtered
by device capabilities, without a flash commit; this fallback needs live verification.
Live DPI, RGB and readback validation is described below. Volatile report-rate changes and
switching to another safe profile remain unverified or rejected on this onboard configuration.

The 2026-12-17 cutover attempt used a fresh double-read backup at
`~/.local/state/hax/artifacts/g502-driver-2026-12-16/rust-owner-precutover-run1/`.
It differs from the older spare-test backup on active page 1 (current three DPI stages
`800/1600/2400`), so the older image must not be restored over the current configuration.
Both old services were stopped/masked for read-only owner validation, then the first full-owner
trial repeatedly failed color sync (`HID++ device error 0x02`). The Rust service was disabled and
stopped, the original Python unit restored, and ratbagd and the Python deck re-enabled and started.
`compare-backup` confirmed identity, geometry and all sectors after rollback; volatile RGB and
DPI/rate/profile setters remain separately unvalidated. The log, installed-unit copy, and tested
enter/rollback scripts are retained beside that backup. A follow-up diagnostic build labels each
LED HID++ feature/function error and throttles automatic retries to 30 seconds; it does not yet
establish which command failed or justify leaving the Rust service enabled. The installed user
unit uses `G510_SOCKET=/tmp/g510d.sock`; the template defaults to the packaged system daemon's
socket and must be overridden for deployments whose G510 daemon serves another path.

A second short diagnostic attempt on 2026-12-17 stopped before its RGB setter: the client tried
`owner status` before the newly started socket was ready (`ENOENT`). Both legacy services were
restored, and `g502d` remained disabled. The preflight matched the backup, but post-rollback
comparison found active page 1 changed: its four stored LED RGB records changed from `#3daee9`
to `#dc0000`, with matching updated CRC; the G510 keyboard currently reports `220 0 0`.
At that time, `examples/plugins/g502_deck.py` called `set_color(..., persist=True)` and
`mouse.commit()` on keyboard-color changes, which can account for the drift after the legacy
service restarted; the diagnostic Rust client did not reach a setter. A subsequent read-only
backup under `~/.local/state/hax/artifacts/g502-driver-2026-12-16/rust-owner-drift-after-run2/`
was interrupted by HID++ timeout after page 8 and has **no completed manifest**. Retain it as
partial evidence, not a restore image. No sector was restored. The persistent-color churn was
subsequently removed and a new complete current backup was collected. The contextual LED error
had not yet been observed on hardware at the time of this run.

That follow-up isolated the failure on 2026-12-17: the owner had already written and read back
both `0x8070` RGB zones, but `0x1300` function 5 returned device error `0x02` while setting the
DPI-indicator LED state. The legacy Python helper did not check the function-5 reply. Rust now
takes software control *before* reading that state (matching Python) and skips the write if
ownership already leaves the indicator in ON mode; a different state still requires a verified
function-5 write or fails closed. A new complete, double-read, verified backup is at
`~/.local/state/hax/artifacts/g502-driver-2026-12-16/rust-owner-stable-run3/`.
The legacy deck was changed to synchronize keyboard RGB in RAM only, avoiding `persist=True`
and a ratbag profile commit for each color change; L4 still commits profile selection once.
In the subsequent bounded run-4 diagnostic, the Rust owner accepted `set-rgb '#dc0000'` with
`persistent:false`, both zones read back `#dc0000`, and the post-rollback complete sector
comparison matched the run-3 backup. The original two services were restored and Rust disabled.
In later bounded runs, a RAM-only DPI change from 2400 to 1600 and back succeeded. A bounded
`cycle-dpi` request advanced from 2400 to 800 (stage 1/3), then restored 2400;
`cycle-profile` refused as expected because the current directory enables only one writable
profile. The pointer and F13 keyboard evdev endpoints remained discoverable; this does **not**
replace a physical F13 press check.

The volatile report-rate attempt from 1 to 2 ms failed with HID++ error `0x02` on the tested
firmware in onboard mode, despite advertising both intervals. The run-5 rollback also attempted
to set the original 1 ms and received `0x02`; this is not evidence that the rate changed: the
subsequent owner status still read 1 ms and DPI 2400/page 1. Before handing back control, all
sectors matched the run-3 backup with old clients still masked. The legacy services were then
restored. The retained `owner-controls-run5-rate.json` is empty and no raw setter reply was
captured; the stderr in `owner-controls-run5-restore-rate.log`, the scripted command sequence and
later status establish the rejection and unchanged readback, not its firmware cause. libratbag
sends the same `0x8060` function-2 interval byte; do not silently switch to host mode or write
the active profile sector just to claim a working rate setter. The Rust owner now reports that
function in its error, but live adjustable rate is still unavailable in the preserved onboard
configuration. Upstream `hidpp20_adjustable_report_rate_set_report_rate` uses short-report function
2 with one interval-millisecond byte; this matches Rust's payload, but does not explain firmware
rejection in onboard mode.
In run 6, the G510 `g502_hero` page registered but its LCD update was checked before the next
one-second deck tick and still showed INITIALIZING. Run 7 waited for the visible page to update:
`DPI:2400 | 1000Hz`, `Prof:1/5 | Stg:3/3`, `RGB:#dc0000 SYNC`. Forty-five alternating RAM-only
RGB socket frames succeeded with checked two-zone effect readback and no sector drift, but took
4.806 seconds: 107.32 ms mean frame-start spacing and a 420.973 ms worst gap against a 66.7 ms
15 Hz target. The tested rollback stopped Rust cleanly and restored both old services. The running
X11 xbindkeys process uses `~/.config/hax/xbindkeysrc`, with `c:191` for ARXANT Terminal and
`Control+Shift + c:191` for whisper.cpp; a physical F13 press under Rust was not tested. (Since
2026-12-17 bare `c:191` is unbound and G6 launches ARXANT Terminal; see the top status note.) A
sustained 15 Hz rainbow and lasting owner cutover remain unverified. Run 8 reduced the owner
accept-loop sleep from 50 ms to 5 ms: ordinary RGB requests took about 50–65 ms, but periodic
visible-page ticks caused 472–509 ms stalls, and 45 frames took 3.500 seconds (78.607 ms mean
start spacing). Both zones read back the original color and every sector again matched the run-3
backup after Rust stopped; the old services were restored. Run 9 introduced a connection-scoped,
deck-only cache: the initial tick fully validates enabled sectors and later ticks check live
selectors, directory entries and the active profile's stage header; explicit socket status still
performs full double-read/CRC validation. With the LCD page visible, 45 acknowledged socket RGB
frames took 2.969 seconds (66.669 ms mean start spacing), but two visible-tick stalls reached
170.061 and 189.757 ms RTT (189.765 ms worst start gap). The mean reflects catch-up frames, not
uninterrupted 15 Hz pacing. LCD DPI/rate/stage and both RAM-only zones read back correctly; the
post-stop sectors matched the run-3 backup and both old services resumed active/enabled. The cache
cannot detect a sector change beyond its checked headers until a selector/header change forces a
fresh full read; physical F13, intermediate keyboard-rainbow synchronization and sustained
15 Hz remain unverified. Run-9 evidence is in the durable G502 artifact directory under
`owner-run9-*`.
A later three-second run-10 test exercised the actual `rainbow.py` keyboard-to-owner bridge with the
G502 page visible. The plugin selected live owner `0x8070` and reported no color-write errors;
keyboard RGB and both mouse zones returned to `#dc0000`, the post-stop sectors matched the run-3
backup, and the old services resumed. A single benign owner broken-pipe log came from the plugin's
connect-and-close availability probe. Intermediate zone colors and rainbow frame pacing were not
sampled, so this verifies the routing/final-state boundary, not sustained 15 Hz synchronization.
Run 11 replaced synchronous visible-LCD reads with a query-at-a-time scanner: socket clients are
admitted between probes, each probe checks both legacy owners' inactive/masked state, cache misses
double-read and CRC-check enabled sectors, and completed telemetry is published only after final
selector checks. The cached path also rechecks mode, active address and DPI index before publishing;
changes force a full scan. A pre-mask `compare-backup` timed out with both legacy clients running,
without changing service state; the bounded owner window instead compared against the verified
run-3 backup after masking both clients. With the LCD visible, 45 acknowledged checked RGB frames
took 3.126 seconds: 69.579 ms mean spacing, 142.918 ms worst gap and 142.912 ms worst RTT. Six
gaps exceeded 75 ms (frames 2, 8, 15, 18, 31 and 34); the median RTT was 64.055 ms. The LCD
showed DPI 2400, 1000 Hz and stage 3/3; both zones read back RAM-only `#dc0000`. DPI, rate and
page remained 2400, 1 ms and page 1; every sector matched the run-3 backup after Rust stopped,
and the old services resumed active/enabled while `g502d.service` remained disabled. Per-query
systemd subprocess checks and serial RGB readback remain potential contributors to the gaps;
run 11 does **not** establish sustained 15 Hz or fresh LCD updates during every intermediate frame.
Evidence and the tested rollback script are retained under `owner-run11-*` and
`owner-lcd-rgb-run11.sh` in the durable G502 artifact directory.
Run 12 replaced per-probe `systemctl` subprocesses with fresh synchronous systemd D-Bus reads over
persistent system and user-manager private-peer connections. The process still performs the
original `systemctl` startup check; every later gate reads manager `GetUnitFileState`, then
`GetUnit`/`ActiveState`, requiring exactly `masked` and `inactive`. An exact `NoSuchUnit` is treated
as inactive **only after** a confirmed mask; all other missing states, errors, disconnects and
non-masked units fail closed. A masked-window read-only test matched `systemctl` for both units;
30 fresh state pairs took 24.437 ms (0.815 ms/pair), versus the earlier one-sample subprocess
measurement of ~28 ms/pair. Under the visible LCD, 45 acknowledged checked RGB frames took 2.950
seconds, with 66.669 ms mean spacing, 99.710 ms worst gap at frame 17, 99.703 ms worst RTT and
16.646 ms median RTT. The visible LCD showed DPI 2400/1000 Hz and stage 3/3; both zones read back
RAM-only `#dc0000`. Post-stop sectors exactly matched the run-3 backup, and the old services
returned active/enabled while Rust remained disabled. The one ~100 ms gap means **sustained 15 Hz
is still unproven**; no latency cause was assigned without a transaction-level trace. Evidence and
rollback script are retained under `owner-run12-*` and `owner-lcd-rgb-run12.sh` in the durable G502
artifact directory. Building the fast gate needs `libsystemd-dev` (runtime `libsystemd0`).
Run 13 retained bounded slow-operation timing while 120 checked frames ran with the LCD visible.
Six gaps exceeded 75 ms (worst 113.138 ms), all ending about 22 ms after the once-per-second
`g502d` deck tick. The tick took 51–100 ms on those frames because it synchronously sends G510
`ListPages` and `GetStatus` requests; `src/ipc.rs` previously slept 50 ms after an empty
nonblocking `accept`. The G510 IPC listener now polls for readiness, still checking shutdown every
50 ms; offline tests cover prompt client wake and 40 sequential page/status requests. Run 14 used
the rebuilt G510 daemon only for a reversible trial (the installed original binary was backed up):
120 checked frames averaged 66.667 ms spacing, with **one** gap above 75 ms, 140.703 ms at frame
18. That request coincided with a 126.284 ms synchronous systemd ownership-gate call, not a G510
IPC tick or an unchecked RGB write. The LCD and both-zone readback passed; post-stop sectors
matched the stable run-3 backup, and the two legacy G502 owners resumed active/enabled. These runs
isolate two different blockers but do **not** establish uninterrupted 15 Hz under manager stalls.
The original `/usr/local/bin/g510d` binary was restored, and the Rust owner remains disabled.

Read-only follow-up after run 14 checked Linux's upstream `drivers/hid/hidraw.c`
(master source, retrieved 2026-12-17): `hidraw_open` increments an open count and admits further
openers without inspecting `O_EXCL`; `hidraw_write` and the report ioctls do not check an
exclusive owner. `HIDIOCREVOKE` marks only the calling open handle revoked, not other clients.
The installed `/usr/include/linux/hidraw.h` exposes no exclusive-grab ioctl. These upstream
sources are not a disassembly of the running Proxmox kernel, but they provide no supported
hidraw lease on which to base this cutover. `flock` only coordinates cooperating Rust clients;
evdev `EVIOCGRAB` would capture input without excluding HID++ writers, and USB interface
claim/detach would risk ordinary pointer or F13 operation. The running LSM list does not include
BPF LSM; no BPF exclusion has been installed or validated.
Upstream source: https://raw.githubusercontent.com/torvalds/linux/master/drivers/hid/hidraw.c

A read-only C probe matching `owner_gate.rs`'s six sequential manager calls sampled 600 state
pairs with the existing services active, without touching HID++ or changing service state.
The system manager's `GetUnitFileState` mean/max were 3.084/6.981 ms; its `GetUnit` and
`ActiveState` maxima were 3.740/0.632 ms. The user manager's respective maxima were
3.075/0.513/0.189 ms; no call exceeded 10 ms in this 3.060-second sample. This does
**not** identify which call produced run 14's 126.284 ms gate stall or establish a latency
ceiling, and active-unit timings are not a masked-window measurement. Probe source, executable
and output: `owner-gate-rpc-attribution.c`, `owner-gate-rpc-attribution` and
`owner-gate-rpc-attribution.log` in the durable G502 artifact directory.

A signal-driven gate would have to subscribe before its initial state snapshot, reject gaps,
manager restarts and bus disconnects, track both active and unit-file states (including unmasking),
and exclude activation during each HID++ write/readback. Neither an unchecked TTL nor deferring
a check until after a write proves this; the current six sequential fresh calls themselves do
not make a cross-manager atomic snapshot or prevent a check-to-use race. Moving those calls to
an asynchronous queue still delays or skips frames on a stalled fresh check. There is currently
**no validated safety-equivalent nonblocking gate** with strict 66.7 ms per-frame spacing; keep
the legacy owners active and the Rust owner disabled. No additional window had been attempted then.
A [scoped HID-BPF feasibility design](G502-HID-BPF-GATE-DESIGN.md) identifies outgoing
kernel hooks on this host. A synthetic-only UHID trial verified interception of already-open
hidraw writers while leaving input available, but also confirmed **fail-open on link detach**.
The root-owned lifecycle proof failed: the user-managed Python unit can be unmasked or
started through user-writable higher-priority unit paths while an asynchronous BPF policy
still permits Rust writes; pinned links also do not protect a replacement HID device.
The mask-transition and reconnect gaps remain unsolved; no guard touched the G502.

Runs 15–16 narrowed the remaining gate stall without replacing the fresh gate. Run 15's first
invocation aborted before changing services because an earlier staged Python-unit copy occupied
the historical helper path. A new isolated staging path was used for the second attempt, which
masked both writers, verified sector equality and started Rust, but captured no RGB frames:
`g510ctl page 8` acknowledged an *asynchronous* switch, and immediate status still reported
page 1. Rollback restored the original G510 binary, socket, three dynamic pages and legacy
owners, but initially missed the pre-trial keyboard `#3daee9` after G510 restart; live and
power-on G510 colors were immediately restored and verified. Keep the run-15 script as-run,
not reusable. Run 16 waited for both the visible page and updated LCD text and used a new
rollback that asserts socket, pages, page selection and both keyboard RGB values.

Run 16 collected 300 acknowledged RAM-only checked RGB frames over 19.956 seconds with the
G502 LCD visible: mean spacing 66.667 ms, **maximum gap 314.076 ms**, maximum socket RTT
314.068 ms, four gaps above 75 ms. The frame-83 request overlapped a **270.145 ms** fresh
ownership check, dominated by the system manager's `GetUnitFileState` call at **264.931 ms**;
its `GetUnit` took 4.140 ms, and the masked/unloaded unit had no `ActiveState` property call.
Two other ~30 ms gate checks overlapped ~48 ms socket RTTs. These are per-call wall times,
not proof of how long PID 1 ran or why it was delayed; the nearby user-manager journal jobs
are correlation, not a demonstrated cause. The 66.667 ms *mean* again conceals a strict
15 Hz failure. No unchecked RGB response, signal cache or relaxed mask was used.

Run 16 ended with DPI 2400, interval 1 ms, onboard page 1, both-zone RAM-only RGB readback,
exact backup sector equality, the original G510 binary and `/tmp/g510d.sock`, page 1, the
three original dynamic page IDs in order, and both G510 colors back at `#3daee9`. The two
legacy writers are active/enabled; Rust is inactive/disabled. The temporary per-RPC trace
was removed from source and the normal release `g502d` rebuilt (SHA-256
`c079e43d7059c3af28e3b4094dbcb98e77aa32c4ea26f608041b6f9ade05edc1`). Run-16
records, a retained diagnostic executable and the restored-state evidence live in
`owner-run16/`; the new trial script is `owner-gate-rpc-run16.sh`. No lasting cutover.

Read-only follow-up checked systemd 257's `src/core/unit.c:4126` and
`src/core/dbus-manager.c:2267`. `Unit.UnitFileState` on a deterministic D-Bus unit path
returned `masked` for an unloaded masked `apparmor.service` even when `GetUnit` returned
`NoSuchUnit`, but the property implementation **caches** `u->unit_file_state` for a loaded
unit. The manager's `GetUnitFileState` calls `unit_file_get_state` for each request. The
property is therefore not a fresh equivalent for active/unmasked units or arbitrary
on-disk mask changes. A missing valid service returned an empty property and `not-found`
load state, which must fail closed. Neither a shortcut property read nor a shorter timeout
can remove a 265 ms gate stall while preserving fresh inactive+masked admission and every
RGB frame. The bounded upstream v257 excerpts and read-only probe outputs are retained in
`owner-run16/`; no service state or HID++ access was changed for this follow-up.

On the first G510 restart after run 14, the original binary selected `/run/user/1000/g510d.sock`
rather than its previous `/tmp/g510d.sock` because the runtime directory had become available; the
run-14 wrapper incorrectly treated `g510ctl`'s successful process exit as proof of IPC health.
A scoped persistent drop-in at `/etc/systemd/system/g510-status.service.d/g502-socket-compat.conf`
now pins `G510_SOCKET=/tmp/g510d.sock`; the system-unit template and Debian system-unit staging
also declare it for future installs. After restarting the original G510 service and then the three
user plugins in the original order, `/tmp/g510d.sock` served `hax_cockpit`, `qihse_mesh`, and
`g502_hero`, with original keyboard RGB and page 1 intact. Do not reuse the run-14 wrapper's
unqualified rollback check. The scripts, G510 binary backup, journals and measurements are retained
under `g510-ipc-owner-run14.sh` and `owner-run13-*`/`owner-run14-*` in the durable artifact directory.
The Python legacy RGB and rainbow helpers now refuse direct hidraw fallback when
`g502d.service` state cannot be inspected, instead of assuming an unavailable `systemctl` means
Rust is absent. The optional `g510-thumb-launch.service` passively observes the G502
pointer node with `BUTTON=BTN_EXTRA`, `MODE=read`; it is now installed but disabled and its
configured `COMMAND` is empty, and whether that physical button overlaps the F13 keyboard
collection remains unverified. Neither listener belongs to the Rust HID++ owner.

The owner requires `ratbagd.service` inactive **and masked** (it is D-Bus activatable), and the
user `g510-g502-deck.service` inactive **and masked**. It checks before startup, every IPC
operation and before each visible-page HID++ probe; it drops its device on failure. The startup
check uses `systemctl`; subsequent checks use fresh persistent-bus requests, not cached signals or
a TTL. The old Python plugin is an HID++ LED writer *and* a ratbag profile writer, not just a
display applet. Its installed user unit is a local file, so masking requires first safely
relocating that exact file; disabling alone is not accepted. The unit template
`assets/g502d.service.in` is staged by the Debian builder but never auto-enabled; `install.sh`
installs its binary without changing service ownership. The separate
`examples/plugins/rainbow.py` routes mouse effects through the owner socket when available, with
a short override lease so keyboard color sync does not interrupt the sweep; its final mouse color
is RAM-only under the owner. The old raw HID++ helper rejects a live owner. Legacy script paths
remain available only when the owner is absent. A private socket and known-service checks do not
prevent arbitrary other same-user hidraw clients; exclusivity is procedural, not a kernel lock.

A coordinated migration window requires: preserve the installed old unit and its enabled state in
the durable G502 artifact directory; build/test `g502d` and verify the old clients' statuses;
stop/mask both owners (including the local-file user unit), verify both inactive/masked, then
create a **fresh** complete `g502ctl backup NEW_DIRECTORY` and `compare-backup` under exclusive
ownership before starting Rust (pre-mask reads can contend with legacy HID++ traffic); install
the staged Rust user unit and start it; check `g502ctl owner status`, LCD page and L3/L4,
readback-controlled two-zone RGB, pointer/F13 behavior, and the unit states. Keep the F13 xbindkeys
binding unchanged. If anything fails, stop `g502d`, remove its socket via its normal shutdown,
verify DPI 2400, interval 1 ms, onboard page 1 and sector equality against the fresh verified backup
while both legacy writers remain masked; only then unmask ratbagd, restore the exact saved
Python unit, reload the user manager, and re-enable/start the original two services. If any
check fails, keep old writers masked and investigate. Do **not** run the old profile
restore command to roll back volatile DPI/LED changes or assume sector equality proves recovery.
Do not start a cutover without the saved unit, verified backup, release binaries and direct service
rollback path. Physical mapping, real macros, arbitrary interrupted active-profile flash recovery
and a kernel-enforced exclusive hidraw lease remain unverified; this is not yet the full driver.
