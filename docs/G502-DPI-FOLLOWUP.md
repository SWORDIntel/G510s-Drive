# G502 HERO DPI buttons — pending work

## Verified on the operator's G502 SE HERO (`046d:c08b`), 2026-12-16

- Physical upper/lower DPI-button presses produced no identifiable Linux key event and did not change the onboard DPI index. This **does not** prove either switch is defective: DPI cycling is handled on the mouse.
- Direct HID++ readback (`0x8100`) reports onboard mode, **writable page 1** active, DPI index 0. Independent sensor readback (`0x2201`) reports **1600 DPI**. Active page 1 has only one DPI stage (`1600`); button slots 6/7 are DPI previous/next, so neither has another stage to select. Slot 5 sends F13. The physical upper/lower-to-slot mapping remains unverified.
- Inactive writable page 2 has stages `400/800/1600/2400` and the same DPI previous/next button functions, but a different slot-5 assignment. `ratbagctl` reported page 2's 400 DPI as “active” despite the device's direct page-1/1600-DPI readback; **do not use that cached status to select a page or validate a change**.
- Fresh **read-only** private backup: HAX artifacts `g502-dpi/g502-readonly-20261216T192251Z/` under the operator's state directory. It contains all 16 writable pages, the ROM directory and five ROM profiles, per-page hashes and independent identical rereads. Writable pages 0–5 pass their stored CRC; pages 6–15 are erased. The October backup under `tools/g502-flash-backup-20261022-000745/` is historical evidence, **not** a verified writable-profile recovery image. Never commit or publish either dump.

## Proposed next work — requires a separate go-ahead

1. **Temporary, reversible test:** record the current device mode/page/DPI and verify the writable pages still match the backup. With operator approval, switch only the active onboard profile from writable page 1 to page 2; do **not** write profile sectors. Test the upper and lower buttons separately, using direct HID++ page/index/sensor-DPI readback to label each physical button. In all outcomes, restore page 1 and verify original mode/page/DPI, F13 thumb behavior and lighting; check again after a reconnect. Page 2 temporarily changes other button mappings, so coordinate this test with the operator.
2. **Persistent fix, only if requested:** decide whether to add multiple DPI stages to the existing page-1 profile while preserving all existing button, macro and RGB fields, or use another profile. Before any profile-sector write, obtain **explicit authorization and a fresh complete backup at that time**; validate the format-2 parser's byte-for-byte round-trip, sector CRC, readback and a rollback procedure. Do not write firmware or profile sectors as part of this note.

Success means the two physical buttons are distinguished, DPI-down/up work with more than one stage on the intended active profile, and all prior G510/G502 mappings and lighting still work after a reconnect. No profile switch or sector write is authorized by this document.
