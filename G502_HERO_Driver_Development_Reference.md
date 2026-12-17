# Logitech G502 HERO — driver development reference

**Research date:** 16 December 2026.  
**Target:** wired Logitech G502 HERO, normally USB `046d:c08b`; the user confirmed this model.  
**Purpose:** a public documentation and source map for an independent host driver or configuration utility, with Linux as the practical starting point.  
**Validation status:** documents and source code inspected; no access to the user's mouse, no device commands executed and no hardware behaviour validated in this session.

## 1. Finding and recommended starting point

There is enough public protocol documentation and implementation code to build a userspace G502 HERO configuration driver. Start with Logitech's HID++ framing, libratbag's implementation, and the published C08B feature dump. The device definition selects `hidpp20` and enables the `INDEX_OFFSET` quirk. [S01] [S07] [S08]

For a Linux implementation, my recommendation is to preserve ordinary kernel mouse input and use HIDAPI's hidraw backend, or hidraw directly, for configuration. Keep feature discovery, request/reply handling, profiles and the user interface separate. Add a resident service only if host-side mappings or application-specific profiles require it. HIDRAW is explicitly intended to support userspace drivers that construct their own HID reports. [S27]

I did not locate a manufacturer-issued HERO 25K register/electrical datasheet, G502 HERO schematic, complete board BOM or verified exact MCU part number. The manufacturer specification identifies a 32-bit ARM processor. Sensor-level research exists, but the material found is principally associated with another HERO implementation, the G305. [S04] [S32]

## 2. Official product documents and specification sheets

| Source | What to use it for | Qualification |
|---|---|---|
| [Official specification][S02] | Model, tracking limits, polling, onboard memory, cable | Contains a conflicting 290 mm dimension; use the manufacturer PDF below for dimensions |
| [Official setup guide PDF][S03] | Physical button map; default profiles; DPI indicators; wheel mechanism | English printed pages 3–12; historical three-profile description |
| [Logitech-authored two-page specification PDF][S04] | Actual product sheet, processor class, physical dimensions | ©2020 Logitech; hosted by retailer P.C. Richard |
| [Current Logitech product page][S05] | Current product identity and advertised capabilities | Introductory and detailed DPI text are inconsistent |
| [Firmware 127.1.7 release note][S06] | Explains addition of profiles four and five | Historical updater; this document is evidence, not an instruction to install it |
| [HERO 25K announcement][S09] | Explains the 16K-to-25.6K upgrade | Dated 15 September 2020; explicitly includes G502 HERO |

### Verified baseline

| Property | Published value | Evidence |
|---|---|---|
| Product model number | M-U0047 | [S02] |
| USB identity | VID `046d`, PID `c08b` | [S01] |
| Sensor range | 100–25,600 DPI in current technical specifications | [S02] |
| Maximum advertised report rate | 1000 Hz / 1 ms | [S02] |
| Tracking speed / acceleration | >400 IPS / >40 G | [S02] |
| Programmable controls | 11 | [S03] |
| Mechanical wheel-mode control | Additional physical control; expressly not programmable | [S03] |
| Onboard profiles | Up to five, subject to firmware | [S06] |
| Processor class | 32-bit ARM; exact part unverified | [S04] |
| Dimensions / mass | 132 × 75 × 40 mm; 121 g excluding cable | [S04] |
| Adjustable ballast | Five 3.6 g weights | [S03] |

**Documentation differences:** firmware 127.1.7, released 7 February 2019, enabled profiles four and five and erased existing profiles during that update. Logitech's September 2020 announcement raised the supported maximum from 16,000 to 25,600 DPI through a G HUB update. These explain why older manuals describe fewer profiles and lower maximum DPI. Discover the attached device's capabilities. [S06] [S09]

The technical specification gives a 100-DPI minimum while some marketing text starts at 200. The support page's 290 mm dimension conflicts with the manufacturer sheet's 132 mm. These are source discrepancies; they should not become hardcoded driver assumptions. [S02] [S04] [S05]

## 3. The most useful implementation sources

| Project / document | Language or type | Exact material worth reading |
|---|---|---|
| [Logitech cpg-docs][S07] | Manufacturer protocol documentation | HID++ packet framing and feature-ID discovery |
| [libratbag device definition][S01] | Device metadata | USB match and G502 HERO quirk |
| [libratbag HID++ implementation][S10] | C | Feature operations, onboard-memory access, capability-dependent behaviour |
| [libratbag HID++ header][S11] | C | Structures, feature constants and public interfaces |
| [libratbag device driver][S12] | C | Integration of DPI, report rates, LEDs and profiles into a configuration driver |
| [libratbag transport][S13] | C | hidraw writes, response polling and transport handling |
| [Solaar C08B device dump][S08] | Device observation | Firmware, protocol version and available feature IDs |
| [Solaar C08B issue and wire logs][S14] | Firsthand device traces | Concrete requests and responses, host/onboard-mode behaviour |
| [cvuchener/hidpp][S15] | C++ | Feature interfaces, profiles, macros and command-line tools |
| [cvuchener profile-format document][S16] | Tool-format documentation | XML representations and device-family distinctions; not a standalone HERO binary specification |
| [lexr1/omm.py][S17] | Python | G502-oriented onboard-memory import/export, button and RGB examples |

`cvuchener/hidpp` documents testing of HID++ profile format 2 with G502 Spectrum; its scope does not independently prove every operation on HERO. `omm.py` lists C08B among tested models but its documented platform testing is Windows 10; Linux/macOS compatibility was not established by this review. Treat both as implementation references and validate on the target. [S15] [S17]

### Source licensing

| Source | Inspected licence declaration |
|---|---|
| libratbag | MIT, including inspected HID++ source headers [S18] |
| Solaar | GPL version 2 [S19] |
| cvuchener/hidpp inspected feature/profile headers | GPL version 3 or later [S20] [S21] |
| omm.py | Repository identifies GPL-3.0 [S17] |
| HIDAPI | Choice of GPLv3, BSD-style or original HIDAPI licence [S30] |

For implementation reuse, retain the relevant notices and check the specific files copied. The source map does not grant a new licence to any third-party material.

## 4. USB topology and descriptor evidence

[OpenLogi issue #392][S22] contains a firsthand `lsusb -v` dump for a wired C08B device with `bcdDevice 27.03` and configuration string `U127.03_B0010`.

| Interface | Class / role in the observation | Interrupt IN endpoint | Maximum packet | HID report-descriptor length |
|---|---|---|---|---|
| 0 | HID boot mouse | `0x81` | 8 bytes | 67 bytes |
| 1 | Additional HID interface | `0x82` | 20 bytes | 151 bytes |

The same observation reports USB 2.00, full-speed 12 Mb/s, one configuration, interval 1 on both interrupt endpoints and advertised maximum power of 300 mA. **These are observations for that unit.** [S22]

**The actual report descriptors in that dump are marked unavailable.** Their lengths are known; their complete bytes were not established here. A separate G502 report-descriptor discussion found during research was for `c07d`, so it was excluded as evidence for C08B. Do not substitute another G502 variant's descriptor. [S22] [S35]

Implementation recommendation: enumerate HID collections and inspect descriptors/interface identity before opening a transport. A VID/PID-only first-match selection can choose the wrong interface. Keep the standard mouse interface usable while the configuration channel is open. [S27] [S28] [S29]

## 5. HID++ transport and discovery

### Framing

| Byte(s) | Meaning |
|---|---|
| 0 | Report ID: `0x10` for a 7-byte report or `0x11` for a 20-byte report |
| 1 | Device index; `0xff` for this wired-device path |
| 2 | Runtime feature index |
| 3 | Function number in the high nibble; software ID in the low nibble |
| 4 onward | Parameters: three bytes in a short report, sixteen in a long report |

The feature ID, such as `0x8100`, is resolved to a runtime index through root feature index zero. Match responses using the request identity, including software ID. An observed C08B reports HID++ 4.2; Logitech's root documentation classifies major `0x04` within the HID++ 2.0 family. [S07] [S08] [S23]

**HID++ “feature” is a protocol service, not the USB HID Feature-report transfer type.** libratbag sends HID++ requests through ordinary `write()` on hidraw. With HIDAPI the corresponding operation is `hid_write()`, including the report-ID byte. On USB devices without interrupt OUT, Linux hidraw sends output through control `SET_REPORT`. Do not select `hid_send_feature_report()` merely because a command accesses a HID++ feature. [S13] [S27] [S29]

### Discovery sequence

1. Match the physical device and select its HID++ collection/interface.
2. Read root protocol version and device/firmware identity.
3. Resolve required feature IDs through root `GetFeature` and enumerate the feature set when available.
4. Record feature versions and flags alongside indexes.
5. Query per-feature capabilities before presenting settings.

Root function 0 resolves a big-endian 16-bit feature ID; function 1 obtains the protocol version and can echo a ping byte. Root feature version 1 adds a feature-version field to discovery responses. [S23]

I recommend a serialized request queue initially, bounded timeouts, explicit error decoding and a separate event-dispatch path. Record the raw response for an unsupported command instead of interpreting silence as success. On reconnect, rediscover indexes and reapply only intended volatile state.

## 6. G502 HERO feature map

The published Solaar C08B dump records firmware `U1 27.03.B0010`, bootloader `BOT 81.00.B0002`, and nineteen features. The following are the useful public configuration services from that observation. **IDs are the lookup keys; the driver's indexes should come from discovery.** [S08]

| ID | Service | Driver purpose |
|---|---|---|
| `0x0000` | Root | Discover features; protocol version |
| `0x0001` | Feature set | Enumerate supported services |
| `0x0003` | Device firmware information | Identify firmware and transport |
| `0x0005` | Device name | Identify the device |
| `0x1300` | LED control | Indicator behaviour |
| `0x2201` | Adjustable DPI | Query and change sensor sensitivity |
| `0x8060` | Report rate | Query/change polling configuration |
| `0x8070` | Colour LED effects | Query lighting regions/effects |
| `0x8100` | Onboard profiles | Modes, profiles and persistent memory |
| `0x8110` | Mouse button spy/filter | Raw button state and host-mode mapping |

The recorded feature set lacks `0x1b04` generic reprogrammable controls and `0x8071` RGB effects. Use the services actually discovered. The dump also lists hidden/internal and signed-update-related features; their presence does not establish a public programming contract for arbitrary operations. [S08]

### DPI and polling

Use the queried DPI list/range instead of a compiled maximum. The C08B trace includes values corresponding to 100–25,600 DPI with 50-DPI steps; its polling bitmap supports 1, 2, 4 and 8 ms, equivalent to 1000, 500, 250 and 125 Hz. Stored profile settings and current host-mode settings are distinct. [S14]

Read the DPI and report-rate functions in [S10] and the higher-level integration in [S12]. A UI should make explicit whether an operation changes the active session or a saved profile. Verify the result after a profile switch and after reconnect.

Solaar's decoder treats a DPI-list value with its top three bits set as a range-step marker: the low thirteen bits are the step between the preceding and following bounds. Report-rate bitmap bit n represents n + 1 milliseconds. [S41]

### Lighting

The product specification advertises one LIGHTSYNC RGB zone, while Solaar labels the C08B protocol's two LED entities Primary and Logo. A protocol entity count is not the same definition as a marketing RGB-zone count. Query location IDs and supported effects, then verify which physical lights they affect. [S02] [S14]

Check the effect setter's persistence argument explicitly; a lighting write is not necessarily volatile merely because it was issued as a live command. [S10]

### Buttons and host mode

Read [IMouseButtonSpy.h][S20] and [its companion implementation][S40]. They define raw button events independent of profile remapping, a big-endian 16-bit state bitmap, start/stop observation functions and temporary mapping operations. The header states that these mappings require host mode and reset with the mouse. [S20] [S40]

[libratbag issue #1831][S24] reports direct C08B investigation. It is useful empirical evidence, but some function names are explicitly inferred and it claims observation begins automatically on that author's unit. Check start/stop behaviour against the feature implementation and your own capture. Do not treat that issue's broad EVIOCGRAB explanation as an established general kernel rule.

Recommendation: maintain a physical-control map separately from emitted HID usages. Test all eleven controls, simultaneous presses and releases. The mechanical wheel-mode switch is outside the programmable-control map. Scrolling remains a separate movement/axis path. [S03] [S20]

## 7. Onboard profiles and macros

### Exact source files

- [IOnboardProfiles.h][S21]: modes, description response and memory-operation interfaces.
- [ProfileFormat.h][S25] and `ProfileFormat.cpp`: binary profile types and parsing.
- [MacroFormat.h][S26] and `MacroFormat.cpp`: macro encoding.
- [libratbag hidpp20.h][S11]: profile structures.
- [libratbag hidpp20.c][S10]: sector reading/writing, CRC and profile handling.
- [Active-profile index quirk PR][S31]: the G502 HERO-specific index adjustment.

### Function map from IOnboardProfiles

| Function number | Operation |
|---|---|
| 0 | Get description / capabilities |
| 1 / 2 | Set / get mode |
| 3 / 4 | Set / get current profile |
| 5 | Read memory |
| 6 / 7 / 8 | Begin write / write data / finish write |
| 11 / 12 | Get / set current DPI index |

The interface defines mode `1` as onboard and `2` as host-controlled. Its description supplies memory model, profile and macro formats, counts and sector size; reads return 16-byte lines. [S21]

**Use the returned sector size.** libratbag derives CRC placement from `sector_size - 2`, stores the checksum big-endian and handles the last short read by reading a final overlapping 16-byte window. Its write flow has explicit start/data/end operations. [S10]

The `INDEX_OFFSET` quirk converts a one-based active-profile value to the library's zero-based representation. It does not adjust HID++ feature indexes or every numeric field in a profile. [S31]

### Format-2 layout reference

The existing C++ parser provides the following offsets. Use this layout only after the device's description identifies the applicable format; preserve the rest of the sector. Sixteen binding slots in a table do not imply sixteen physical buttons. [S39]

| Byte offset(s) | Interpretation |
|---|---|
| 0 | Report interval in milliseconds |
| 1, 2 | Default DPI index and shifted DPI index |
| 3–12 | Five 16-bit DPI values, little-endian |
| 32–95 | Sixteen four-byte normal button bindings |
| 96–159 | Sixteen four-byte alternate/G-Shift bindings |
| 160–207 | Name: twenty-four UTF-16LE code units |
| 208–218 and 219–229 | Two eleven-byte lighting-effect records |

The parser handles mixed endianness: DPI values and the name use little-endian storage; several values inside a binding use big-endian storage. Decode fields explicitly. [S39]

### Persistence design recommendation

Before implementing writes, export the complete readable profile directory, profile sectors and referenced macro data. Retain raw bytes alongside parsed fields and identify the device/firmware that produced them. Require a parse-and-serialize round trip to preserve all unedited bytes.

The first mutation should affect a single field in an expendable profile. Read it back, compare raw bytes, check integrity, activate it and reconnect the device. Confirm that unrelated profiles and button mappings remain unchanged. Restore the original image and verify the restoration. Once this passes, add broader editing. This is a proposed validation sequence, not a claim that this session tested writes.

Use a format-specific parser for each returned profile/macro format. Avoid writing host-language structures directly to the device: field order, packed layout and endianness need explicit encoding. Preserve unknown fields until their meaning is established.

## 8. Linux and cross-platform development material

| Resource | Use |
|---|---|
| [USB-IF HID specification index][S34] | HID class specification and Usage Tables |
| [Linux HIDRAW API][S27] | Raw reads/writes and descriptor/identity ioctls |
| [Linux HID report-descriptor introduction][S28] | Collections, report decoding and hid-tools workflow |
| [HIDAPI][S29] | Cross-platform HID enumeration and transport |
| [Linux usbmon][S36] | USB transfer capture |
| [USBPcap][S37] | Windows USB capture while observing vendor software |

### Read-only collection on the actual Linux host

These commands are provided for the user's machine; they were not executed against a mouse here. They assume `usbutils`, `ripgrep` and, for recording, `hid-tools` are available. `sudo -n` fails rather than prompting if permission is unavailable.

Identify the device and obtain USB/configuration descriptors:

```bash
lsusb -d 046d:c08b
sudo -n lsusb -v -d 046d:c08b
```

Find matching hidraw sysfs entries without assuming a node number:

```bash
rg -il '^HID_ID=0003:0000046d:0000c08b$' /sys/class/hidraw/hidraw*/device/uevent
```

For each resulting `hidrawN`, substitute that actual name below:

```bash
udevadm info --query=property --name=/dev/hidrawN
od -An -tx1 -v /sys/class/hidraw/hidrawN/device/report_descriptor
sudo -n hid-recorder /dev/hidrawN
```

`hid-recorder` runs until stopped; use Ctrl-C after the desired control sequence. Collect each relevant interface separately. The kernel documentation describes both sysfs descriptor access and hidraw descriptor ioctls. [S27] [S28]

For a useful device evidence bundle, retain USB descriptors, raw report-descriptor bytes, firmware/feature enumeration and a short labelled capture for each control. Include the kernel, tool and firmware versions. Avoid capturing unrelated devices when recording USB traffic.

### Suggested implementation order

1. Discovery and read-only identity/capability reporting.
2. Descriptor-based ordinary input validation.
3. Temporary DPI, rate and lighting controls with readback.
4. Read-only onboard profile export and lossless parsing.
5. A single-profile write/restore test.
6. Host-mode button handling and optional per-application logic.
7. Suspend/resume, reconnect and concurrent-client handling.

For a Rust implementation, a small transport module plus feature-specific codecs is sufficient initially. Treat the published C/C++ implementations as reference behaviour. Keep raw capture fixtures with expected decoded output; use those for parser and transaction tests before adding a GUI. This is an architectural recommendation rather than a claim of a tested Rust implementation.

## 9. Vendor SDKs and lower-level hardware research

[Logitech's Partner Developer Lab][S33] lists its LED SDK and states that G HUB is required for the SDKs. This is useful for application integration or observing vendor behaviour. It does not supply an independent USB driver contract. The advertised LED SDK archive is linked from that page; archive contents were not retrieved in this research.

[hero-re][S32] contains community HERO sensor pinout, SPI, partial register and logic-analyser research. Its associated G305 provenance and older DPI encoding must be kept separate from a verified G502 HERO 25K specification. Use it as a lead if the project later extends to sensor-side firmware or hardware replacement.

[G502-specific compiled protocol notes][S38] offer a broad navigation map into upstream projects. This guide relies on the primary sources for technical conclusions. The compilation mixes source-derived findings, device traces and project probe claims; inspect its labels and linked evidence before reusing any particular byte layout.

## 10. What remains unverified

| Gap | Why it matters / how to close it |
|---|---|
| The user's firmware and feature versions | Query the actual mouse |
| Complete C08B report-descriptor bytes for both interfaces | Read sysfs or HIDRAW descriptor ioctls on the target |
| Exact sensor silicon revision and MCU part | Requires reliable board identification or manufacturer material |
| Full manufacturer schematic / ASIC programming manual | Not located in the public sources inspected |
| All profile formats and sector sizes across revisions | Use description responses and retain raw examples |
| Start/stop behaviour of button observation on the user's unit | Compare primary implementation with a labelled capture |
| Persistent-write and restoration behaviour on the user's unit | Execute the staged validation procedure after read-only work |

No finding here establishes that every feature is implemented by every listed tool. Shared product-family names and matching USB product IDs do not replace runtime capability discovery.

## 11. Source index

All links were located or inspected on 16 December 2026. Branch links are moving references. For implementation work, record the exact repository commit used; the companion source register includes blob IDs for files retrieved directly through the repository connector. A blob ID identifies file contents, not a repository commit.

[S01]: https://github.com/libratbag/libratbag/blob/master/data/devices/logitech-g502-hero.device "G502 HERO device definition"
[S02]: https://support.logi.com/hc/en-us/articles/360023303534-Specification-G502-HERO-Gaming-Mouse "Official G502 HERO specification"
[S03]: https://www.logitech.com/assets/65517/5/g502-hero.pdf "Official setup guide PDF"
[S04]: https://static.pcrichard.com/docs/910-005469_Specifications-Sheet_01.pdf "Logitech-authored specification sheet PDF"
[S05]: https://www.logitechg.com/en-gb/shop/p/g502-hero-gaming-mouse "Official product page"
[S06]: https://support.logi.com/hc/en-us/articles/360025289793-G502-HERO-Gaming-Mouse-Firmware-Update "Firmware 127.1.7 release note"
[S07]: https://github.com/Logitech/cpg-docs/blob/master/hidpp20/README.rst "Official HID++ framing"
[S08]: https://github.com/pwr-Solaar/Solaar/blob/master/docs/devices/G502%20SE%20Hero%20Gaming%20Mouse%20C08B.txt "C08B device feature dump"
[S09]: https://www.logitech.com/blog/2020/09/15/logitech-g-introduces-hero-25k-sensor-the-industrys-highest-performing-dpi-offering/ "HERO 25K upgrade announcement"
[S10]: https://github.com/libratbag/libratbag/blob/master/src/hidpp20.c "HID++ feature implementation"
[S11]: https://github.com/libratbag/libratbag/blob/master/src/hidpp20.h "HID++ feature structures and APIs"
[S12]: https://github.com/libratbag/libratbag/blob/master/src/driver-hidpp20.c "libratbag device driver integration"
[S13]: https://github.com/libratbag/libratbag/blob/master/src/hidpp-generic.c "HID++ hidraw transport"
[S14]: https://github.com/pwr-Solaar/Solaar/issues/2313 "C08B mode and wire-trace discussion"
[S15]: https://github.com/cvuchener/hidpp "C++ HID++ library and tools"
[S16]: https://github.com/cvuchener/hidpp/blob/master/profile_format.md "Profile XML/tool format documentation"
[S17]: https://github.com/lexr1/omm.py "G502-oriented onboard-memory utility"
[S18]: https://github.com/libratbag/libratbag/blob/master/COPYING "libratbag licence"
[S19]: https://github.com/pwr-Solaar/Solaar/blob/master/COPYRIGHT "Solaar licence"
[S20]: https://github.com/cvuchener/hidpp/blob/master/src/libhidpp/hidpp20/IMouseButtonSpy.h "Button observation and temporary mapping interface"
[S21]: https://github.com/cvuchener/hidpp/blob/master/src/libhidpp/hidpp20/IOnboardProfiles.h "Onboard profile protocol interface"
[S22]: https://github.com/AprilNEA/OpenLogi/issues/392 "C08B USB descriptor and feature observations"
[S23]: https://github.com/Logitech/cpg-docs/blob/master/hidpp20/features/0x0000-IRoot.rst "Official root discovery and version protocol"
[S24]: https://github.com/libratbag/libratbag/issues/1831 "C08B button-spy firsthand investigation"
[S25]: https://github.com/cvuchener/hidpp/blob/master/src/libhidpp/hidpp20/ProfileFormat.h "Binary profile parser types"
[S26]: https://github.com/cvuchener/hidpp/blob/master/src/libhidpp/hidpp20/MacroFormat.h "Macro parser types"
[S27]: https://docs.kernel.org/hid/hidraw.html "Linux HIDRAW API"
[S28]: https://kernel.org/doc/html/latest/hid/hidintro.html "Linux HID report descriptors and tooling"
[S29]: https://github.com/libusb/hidapi "HIDAPI"
[S30]: https://github.com/libusb/hidapi/blob/master/LICENSE.txt "HIDAPI licence options"
[S31]: https://github.com/libratbag/libratbag/pull/1799/files "Active-profile INDEX_OFFSET quirk"
[S32]: https://github.com/you-wouldnt-reverse-engineer-a-rat/hero-re "Community sensor-level HERO research"
[S33]: https://www.logitechg.com/en-gb/programs/partner-developer-lab "Official SDK overview"
[S34]: https://www.usb.org/hid "USB-IF HID standards"
[S35]: https://github.com/pwr-Solaar/Solaar/issues/1183 "Related G502 discussion; C07D descriptor is not C08B evidence"
[S36]: https://docs.kernel.org/usb/usbmon.html "Linux USB capture"
[S37]: https://github.com/desowin/usbpcap "Windows USB capture"
[S38]: https://github.com/Ahmedxsaad/g502-hub/blob/main/docs/protocol.md "Compiled G502 HERO protocol source map"
[S39]: https://github.com/cvuchener/hidpp/blob/master/src/libhidpp/hidpp20/ProfileFormat.cpp "Binary profile parser implementation"
[S40]: https://github.com/cvuchener/hidpp/blob/master/src/libhidpp/hidpp20/IMouseButtonSpy.cpp "Button observation implementation"
[S41]: https://github.com/pwr-Solaar/Solaar/blob/master/lib/logitech_receiver/settings_templates.py "Solaar capability and setting decoders"
