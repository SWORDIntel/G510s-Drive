//! Bounded HID++ runtime controls; no mode switch or persistent sector/flash writes.
//! Wire functions and layouts: libratbag src/hidpp20.c and src/hidpp20.h,
//! https://github.com/libratbag/libratbag; RAM-only LED flag: examples/plugins/g502_hid.py.

use super::features::{CurrentDpi, DecodeError, OnboardDescription, ReportRates, SupportedDpi};
use super::profile::{parse_directory, sector_crc_valid, Profile, SECTOR_SIZE};
use super::{Device, Error, ReportTransport};

mod deck_poll;
pub use deck_poll::{DeckPoll, DeckReading};

fn decoded<T>(result: Result<T, DecodeError>) -> Result<T, Error> {
    result.map_err(|_| Error::Protocol("invalid feature payload"))
}

fn feature<T: ReportTransport>(device: &mut Device<T>, id: u16) -> Result<u8, Error> {
    device
        .feature_index(id)?
        .ok_or(Error::Protocol("feature unavailable"))
}

fn first(reply: &[u8]) -> Result<u8, Error> {
    reply
        .first()
        .copied()
        .ok_or(Error::Protocol("empty feature reply"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardProfileStage {
    pub page: u8,
    pub stages: [u16; 5],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnboardTelemetry {
    pub mode: u8,
    pub active_memory_type: u8,
    pub active_page: u8,
    pub current_dpi_index: u8,
    pub profile_count: u8,
    /// Only enabled, CRC-valid writable format-2 profiles are included.
    pub profiles: Vec<OnboardProfileStage>,
    directory_header: [u8; 32],
    profile_headers: Vec<(u8, [u8; 16])>,
}

fn onboard_state<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
) -> Result<(u8, u8, u8, u8), Error> {
    let mode = first(&device.query(index, 2, &[])?)?;
    if !matches!(mode, 1 | 2) {
        return Err(Error::Protocol("unknown onboard mode"));
    }
    let active = device.query(index, 4, &[])?;
    if active.len() < 2 || active[0] > 1 {
        return Err(Error::Protocol("invalid active profile address"));
    }
    let dpi_index = first(&device.query(index, 11, &[])?)?;
    if dpi_index >= 5 {
        return Err(Error::Protocol("invalid current DPI index"));
    }
    Ok((mode, active[0], active[1], dpi_index))
}

fn read_sector<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    page: u8,
) -> Result<[u8; SECTOR_SIZE], Error> {
    fn pass<T: ReportTransport>(
        device: &mut Device<T>,
        index: u8,
        page: u8,
    ) -> Result<[u8; SECTOR_SIZE], Error> {
        let mut sector = [0; SECTOR_SIZE];
        for pos in (0..SECTOR_SIZE).step_by(16) {
            let offset = pos.min(SECTOR_SIZE - 16);
            let block = device.query_long(index, 5, &[0, page, 0, offset as u8])?;
            if block.len() != 16 || (offset < pos && sector[offset..pos] != block[..pos - offset]) {
                return Err(Error::Protocol(
                    "incomplete or unstable onboard sector block",
                ));
            }
            sector[offset..offset + 16].copy_from_slice(&block);
        }
        Ok(sector)
    }
    let first = pass(device, index, page)?;
    if first != pass(device, index, page)? {
        return Err(Error::Protocol("onboard sector changed between reads"));
    }
    Ok(first)
}

/// Read bounded 0x8100 mode, active address and DPI index, plus validated enabled writable stages.
/// Only the observed 255-byte format-2 geometry is supported; no sector write is issued.
pub fn onboard_telemetry<T: ReportTransport>(
    device: &mut Device<T>,
) -> Result<OnboardTelemetry, Error> {
    let index = feature(device, 0x8100)?;
    let desc = decoded(OnboardDescription::parse(&device.query(index, 0, &[])?))?;
    // shortcut: 16 sectors and five profiles; expand only after verifying a larger format-2 device.
    if desc.memory_model != 1
        || desc.profile_format != 2
        || desc.sector_size as usize != SECTOR_SIZE
        || desc.sector_count != 16
        || desc.profile_count > 5
        || desc.profile_count == 0
        || desc.rom_profile_count > 5
        || desc.sector_count <= desc.profile_count
    {
        return Err(Error::Protocol("unsupported onboard geometry or format"));
    }
    let (mode, active_memory_type, active_page, current_dpi_index) = onboard_state(device, index)?;
    if mode == 1
        && ((active_memory_type == 0 && (active_page == 0 || active_page >= desc.sector_count))
            || (active_memory_type == 1
                && (active_page == 0 || active_page > desc.rom_profile_count)))
    {
        return Err(Error::Protocol("active profile outside advertised bank"));
    }
    let directory = read_sector(device, index, 0)?;
    if !sector_crc_valid(&directory) {
        return Err(Error::Protocol("onboard directory CRC mismatch"));
    }
    let entries = parse_directory(&directory, 0, desc.profile_count, desc.sector_count)
        .map_err(|_| Error::Protocol("invalid onboard directory"))?;
    let mut profiles = Vec::new();
    let mut profile_headers = Vec::new();
    for entry in entries.into_iter().filter(|entry| entry.enabled) {
        let sector = read_sector(device, index, entry.page)?;
        let profile = Profile::parse_format2(desc.profile_format, &sector)
            .map_err(|_| Error::Protocol("invalid enabled onboard profile"))?;
        profile
            .validate_crc()
            .map_err(|_| Error::Protocol("onboard profile CRC mismatch"))?;
        let mut stages = [0; 5];
        for (slot, dpi) in stages.iter_mut().enumerate() {
            *dpi = profile
                .dpi(slot)
                .map_err(|_| Error::Protocol("invalid DPI stage"))?;
        }
        profile_headers.push((entry.page, sector[..16].try_into().expect("header width")));
        profiles.push(OnboardProfileStage {
            page: entry.page,
            stages,
        });
    }
    if onboard_state(device, index)? != (mode, active_memory_type, active_page, current_dpi_index) {
        return Err(Error::Protocol("onboard state changed during telemetry"));
    }
    Ok(OnboardTelemetry {
        mode,
        active_memory_type,
        active_page,
        current_dpi_index,
        profile_count: desc.profile_count,
        profiles,
        directory_header: directory[..32].try_into().expect("header width"),
        profile_headers,
    })
}

/// Deck-only cache: check live state and the directory/active settings before reusing a
/// previously CRC-validated snapshot. A changed header forces the full validated reader.
pub fn deck_onboard_telemetry<T: ReportTransport>(
    device: &mut Device<T>,
    cache: &mut Option<OnboardTelemetry>,
) -> Result<OnboardTelemetry, Error> {
    let checked = (|| {
        let Some(snapshot) = cache.as_ref() else {
            return Ok(None);
        };
        let index = feature(device, 0x8100)?;
        let live = onboard_state(device, index)?;
        if (live.0, live.1, live.2)
            != (
                snapshot.mode,
                snapshot.active_memory_type,
                snapshot.active_page,
            )
        {
            return Ok(None);
        }
        let directory_bytes = if snapshot.profile_count <= 3 { 16 } else { 32 };
        for (part, expected) in snapshot.directory_header[..directory_bytes]
            .chunks_exact(16)
            .enumerate()
        {
            let block = device.query_long(index, 5, &[0, 0, 0, (part * 16) as u8])?;
            if block != expected {
                return Ok(None);
            }
        }
        if let Some((_, expected)) = snapshot
            .profile_headers
            .iter()
            .find(|(page, _)| snapshot.active_memory_type == 0 && *page == snapshot.active_page)
        {
            let block = device.query_long(index, 5, &[0, snapshot.active_page, 0, 0])?;
            if block != expected {
                return Ok(None);
            }
        }
        // Recheck the selector after the blocks: a profile switch during reads must not
        // publish stages from the old page, even when the headers happen to match.
        let active = device.query(index, 4, &[])?;
        if active.len() < 2 || (active[0], active[1]) != (live.1, live.2) {
            return Ok(None);
        }
        let mut current = snapshot.clone();
        current.current_dpi_index = live.3;
        Ok(Some(current))
    })();
    match checked {
        Ok(Some(current)) => {
            *cache = Some(current.clone());
            Ok(current)
        }
        Ok(None) => {
            *cache = None;
            let fresh = onboard_telemetry(device)?;
            *cache = Some(fresh.clone());
            Ok(fresh)
        }
        Err(error) => {
            *cache = None;
            Err(error)
        }
    }
}

/// L3: advance only among nonzero stages of the active writable profile via temporary 0x2201.
/// No 0x8100 profile/index setter or flash operation is sent. Returns selected (slot, DPI).
pub fn cycle_dpi_stage<T: ReportTransport>(
    device: &mut Device<T>,
    direction: i8,
) -> Result<(u8, u16), Error> {
    if !matches!(direction, -1 | 1) {
        return Err(Error::Protocol("DPI direction must be -1 or 1"));
    }
    let state = onboard_telemetry(device)?;
    if state.mode != 1 || state.active_memory_type != 0 {
        return Err(Error::Protocol(
            "DPI cycling requires an active writable onboard profile",
        ));
    }
    let profile = state
        .profiles
        .iter()
        .find(|profile| profile.page == state.active_page)
        .ok_or(Error::Protocol("active onboard profile is not enabled"))?;
    let stages: Vec<_> = profile
        .stages
        .iter()
        .enumerate()
        .filter(|(_, dpi)| **dpi != 0)
        .map(|(slot, &dpi)| (slot as u8, dpi))
        .collect();
    if stages.len() < 2 {
        return Err(Error::Protocol(
            "active profile has fewer than two DPI stages",
        ));
    }
    let (supported, current) = sensor_dpi(device)?;
    if stages.iter().any(|(_, dpi)| !supported.supports(*dpi)) {
        return Err(Error::Protocol("profile contains unsupported DPI stage"));
    }
    let current_slot = if profile.stages[usize::from(state.current_dpi_index)] == current.current {
        state.current_dpi_index
    } else {
        let matches: Vec<_> = stages
            .iter()
            .filter(|(_, dpi)| *dpi == current.current)
            .collect();
        if matches.len() != 1 {
            return Err(Error::Protocol(
                "current DPI does not identify a unique stage",
            ));
        }
        matches[0].0
    };
    let pos = stages
        .iter()
        .position(|(slot, _)| *slot == current_slot)
        .ok_or(Error::Protocol("current DPI stage is empty"))?;
    let next = if direction == 1 {
        (pos + 1) % stages.len()
    } else {
        (pos + stages.len() - 1) % stages.len()
    };
    let chosen = stages[next];
    let index = feature(device, 0x8100)?;
    let (mode, memory, page, _) = onboard_state(device, index)?;
    if (mode, memory, page) != (state.mode, state.active_memory_type, state.active_page) {
        return Err(Error::Protocol("active profile changed before DPI setter"));
    }
    set_sensor_dpi(device, chosen.1)?;
    Ok(chosen)
}

/// L4: select the next enabled writable onboard profile with matching button bindings.
/// 0x8100 fn3 takes [memory=0, one-based page, 0] (libratbag hidpp20.c); fn4 reads it back.
/// This sends no sector/flash writes. The caller must reapply its desired volatile RGB afterward.
pub fn cycle_onboard_profile<T: ReportTransport>(device: &mut Device<T>) -> Result<u8, Error> {
    let state = onboard_telemetry(device)?;
    if state.mode != 1 || state.active_memory_type != 0 {
        return Err(Error::Protocol(
            "profile cycling requires a writable onboard profile",
        ));
    }
    let current = state
        .profiles
        .iter()
        .position(|profile| profile.page == state.active_page)
        .ok_or(Error::Protocol("active onboard profile is not enabled"))?;
    if state.profiles.len() < 2 {
        return Err(Error::Protocol("no other enabled onboard profile"));
    }
    let next = state.profiles[(current + 1) % state.profiles.len()].page;
    let index = feature(device, 0x8100)?;
    let before = read_sector(device, index, state.active_page)?;
    let after = read_sector(device, index, next)?;
    if !sector_crc_valid(&before) || !sector_crc_valid(&after) {
        return Err(Error::Protocol("profile changed before selector"));
    }
    // Profile selection reloads button bindings; refuse a candidate that changes F13 or normal mouse input.
    if before[32..160] != after[32..160] {
        return Err(Error::Protocol("candidate profile changes button bindings"));
    }
    let directory = read_sector(device, index, 0)?;
    if !sector_crc_valid(&directory)
        || !parse_directory(&directory, 0, state.profile_count, 16)
            .map_err(|_| Error::Protocol("invalid onboard directory before selector"))?
            .iter()
            .any(|entry| entry.enabled && entry.page == next)
    {
        return Err(Error::Protocol("target profile no longer enabled"));
    }
    let (mode, memory, page, _) = onboard_state(device, index)?;
    if (mode, memory, page) != (state.mode, state.active_memory_type, state.active_page) {
        return Err(Error::Protocol("active profile changed before selector"));
    }
    device.query(index, 3, &[0, next, 0])?;
    let (mode, memory, page, _) = onboard_state(device, index)?;
    if (mode, memory, page) != (1, 0, next) {
        return Err(Error::Protocol("active profile selector readback mismatch"));
    }
    Ok(next)
}

/// Keep the DPI indicator lit with volatile 0x1300 software ownership; preserves the on-index.
/// This is intentionally callable only by a single HID++ owner, not an independent service.
pub fn ensure_dpi_led_on<T: ReportTransport>(device: &mut Device<T>) -> Result<(), Error> {
    let index = feature(device, 0x1300)
        .map_err(|error| Error::Context("0x1300 feature lookup", Box::new(error)))?;
    let info = device
        .query(index, 0, &[])
        .map_err(|error| Error::Context("0x1300 fn0 LED count", Box::new(error)))?;
    if !(1..=16).contains(&first(&info)?) {
        return Err(Error::Protocol("status LED count unavailable"));
    }
    device
        .query(index, 3, &[0, 0, 0])
        .map_err(|error| Error::Context("0x1300 fn3 software ownership", Box::new(error)))?;
    if first(
        &device
            .query(index, 2, &[])
            .map_err(|error| Error::Context("0x1300 fn2 ownership readback", Box::new(error)))?,
    )? != 0
    {
        return Err(Error::Protocol(
            "DPI LED software ownership readback mismatch",
        ));
    }
    let state = device.query(index, 4, &[0]).map_err(|error| {
        Error::Context("0x1300 fn4 DPI LED state under ownership", Box::new(error))
    })?;
    if state.len() < 9 || state[0] != 0 {
        return Err(Error::Protocol("DPI LED state unavailable"));
    }
    // Software ownership may leave the indicator ON. Never send an unnecessary state write.
    if state[1..3] == [2, 0] {
        return Ok(());
    }
    let mut payload = [0; 9];
    payload[..5].copy_from_slice(&[0, 2, 0, state[3], state[4]]);
    device
        .query_long(index, 5, &payload)
        .map_err(|error| Error::Context("0x1300 fn5 DPI LED state write", Box::new(error)))?;
    let after = device
        .query(index, 4, &[0])
        .map_err(|error| Error::Context("0x1300 fn4 DPI LED state readback", Box::new(error)))?;
    if after.len() < 9 || after[..5] != payload[..5] {
        return Err(Error::Protocol("DPI LED state readback mismatch"));
    }
    Ok(())
}

/// Only sensor zero is supported by this runtime interface.
pub fn sensor_dpi<T: ReportTransport>(
    device: &mut Device<T>,
) -> Result<(SupportedDpi, CurrentDpi), Error> {
    let index = feature(device, 0x2201)?;
    if first(&device.query(index, 0, &[])?)? != 1 {
        return Err(Error::Protocol("expected exactly one DPI sensor"));
    }
    let list = device.query(index, 1, &[0])?;
    if first(&list)? != 0 {
        return Err(Error::Protocol("DPI list sensor mismatch"));
    }
    let supported = decoded(SupportedDpi::parse(&list))?;
    let current = decoded(CurrentDpi::parse(&device.query(index, 2, &[0])?))?;
    if current.sensor != 0 {
        return Err(Error::Protocol("current DPI sensor mismatch"));
    }
    Ok((supported, current))
}

/// Cached deck capability data still requires a live, validated sensor-zero reading.
pub fn deck_sensor_dpi<T: ReportTransport>(device: &mut Device<T>) -> Result<CurrentDpi, Error> {
    let index = feature(device, 0x2201)?;
    let current = decoded(CurrentDpi::parse(&device.query(index, 2, &[0])?))?;
    if current.sensor != 0 {
        return Err(Error::Protocol("current DPI sensor mismatch"));
    }
    Ok(current)
}

/// Set temporary sensor-zero DPI, then read back the actual DPI.
pub fn set_sensor_dpi<T: ReportTransport>(device: &mut Device<T>, dpi: u16) -> Result<(), Error> {
    let (supported, _) = sensor_dpi(device)?;
    if !supported.supports(dpi) {
        return Err(Error::Protocol("unsupported DPI"));
    }
    let index = feature(device, 0x2201)?;
    let [hi, lo] = dpi.to_be_bytes();
    let reply = device.query(index, 3, &[0, hi, lo])?;
    // Protocol v0 may return a zero echo; any nonzero echo must agree.
    if reply.len() < 3 || reply[0] != 0 || (reply[1..3] != [0, 0] && reply[1..3] != [hi, lo]) {
        return Err(Error::Protocol("DPI setter echo mismatch"));
    }
    let current = decoded(CurrentDpi::parse(&device.query(index, 2, &[0])?))?;
    if current.sensor != 0 || current.current != dpi {
        return Err(Error::Protocol("DPI readback mismatch"));
    }
    Ok(())
}

/// Report interval in milliseconds and device-advertised bitmap.
pub fn report_rate<T: ReportTransport>(device: &mut Device<T>) -> Result<(ReportRates, u8), Error> {
    let index = feature(device, 0x8060)?;
    let supported = decoded(ReportRates::parse(&device.query(index, 0, &[])?))?;
    let current = first(&device.query(index, 1, &[])?)?;
    if !supported.supports(current) {
        return Err(Error::Protocol("current report interval unsupported"));
    }
    Ok((supported, current))
}

/// Cached deck capability data still validates the live rate against the advertised bitmap.
pub fn deck_report_rate<T: ReportTransport>(
    device: &mut Device<T>,
    supported: ReportRates,
) -> Result<u8, Error> {
    let index = feature(device, 0x8060)?;
    let current = first(&device.query(index, 1, &[])?)?;
    if !supported.supports(current) {
        return Err(Error::Protocol("current report interval unsupported"));
    }
    Ok(current)
}

/// Set an advertised report interval, then verify the current interval.
pub fn set_report_rate<T: ReportTransport>(
    device: &mut Device<T>,
    interval_ms: u8,
) -> Result<(), Error> {
    let (supported, _) = report_rate(device)?;
    if !supported.supports(interval_ms) {
        return Err(Error::Protocol("unsupported report interval"));
    }
    let index = feature(device, 0x8060)?;
    device.query(index, 2, &[interval_ms]).map_err(|error| {
        Error::Context("0x8060 fn2 volatile report-rate setter", Box::new(error))
    })?;
    let current = first(&device.query(index, 1, &[])?)?;
    if current != interval_ms {
        return Err(Error::Protocol("report interval readback mismatch"));
    }
    Ok(())
}

/// Advertised 0x8070 zone count and extended capabilities; bytes 1–2 are NV capabilities.
pub fn led_zones<T: ReportTransport>(device: &mut Device<T>) -> Result<(u8, u16), Error> {
    let index = feature(device, 0x8070)?;
    let reply = device.query(index, 0, &[])?;
    if reply.len() < 5 || !(1..=16).contains(&reply[0]) {
        return Err(Error::Protocol("LED zone info"));
    }
    Ok((reply[0], u16::from_be_bytes([reply[3], reply[4]])))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedZoneDetails {
    pub zone: u8,
    pub description: Vec<u8>,
    pub effects: Vec<Vec<u8>>,
    pub current: Vec<u8>,
}

fn read_zone_details<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    zone: u8,
) -> Result<LedZoneDetails, Error> {
    let description = device.query(index, 1, &[zone])?;
    if description.len() < 5 || description[0] != zone || !(1..=16).contains(&description[3]) {
        return Err(Error::Protocol("LED zone descriptor"));
    }
    let current = device.query(index, 14, &[zone])?;
    if current.len() < 5 || current[0] != zone {
        return Err(Error::Protocol("LED zone readback unavailable"));
    }
    let mut effects = Vec::with_capacity(usize::from(description[3]));
    for effect in 0..description[3] {
        let response = device.query(index, 2, &[zone, effect])?;
        if response.len() < 8 || response[0] != zone || response[1] != effect {
            return Err(Error::Protocol("LED effect descriptor"));
        }
        effects.push(response);
    }
    Ok(LedZoneDetails {
        zone,
        description,
        effects,
        current,
    })
}

/// Read-only bounded zone/effect enumeration. Descriptor payloads remain opaque except for the
/// zone/effect indexes and the fixed RGB effect ID, to avoid inferring unsupported modes.
pub fn led_zone_details<T: ReportTransport>(
    device: &mut Device<T>,
    zone: u8,
) -> Result<LedZoneDetails, Error> {
    let (count, _) = led_zones(device)?;
    if zone >= count {
        return Err(Error::Protocol("LED zone out of range"));
    }
    let index = feature(device, 0x8070)?;
    read_zone_details(device, index, zone)
}

/// Current zone effect payload (zone byte, mode byte, then effect settings).
pub fn zone_effect<T: ReportTransport>(device: &mut Device<T>, zone: u8) -> Result<Vec<u8>, Error> {
    let (count, _) = led_zones(device)?;
    if zone >= count {
        return Err(Error::Protocol("LED zone out of range"));
    }
    let index = feature(device, 0x8070)?;
    let reply = device.query(index, 14, &[zone])?;
    if reply.len() < 5 || reply[0] != zone {
        return Err(Error::Protocol("LED zone effect reply"));
    }
    Ok(reply)
}

/// Apply a fixed RGB effect in RAM only (never persist to flash).
pub fn set_zone_rgb<T: ReportTransport>(
    device: &mut Device<T>,
    zone: u8,
    rgb: [u8; 3],
) -> Result<(), Error> {
    let (count, caps) = led_zones(device)?;
    if zone >= count {
        return Err(Error::Protocol("LED zone out of range"));
    }
    if caps & (2 | 8) != 0 {
        return Err(Error::Protocol("RGB readback or color unavailable"));
    }
    let index = feature(device, 0x8070)?;
    // Legacy devices may implement GetZoneEffect even when extended capability bits are zero.
    // Require readback and bounded descriptors before changing any color.
    let details = read_zone_details(device, index, zone)?;
    apply_zone_rgb(device, index, &details, rgb)
}

/// Reuse a descriptor verified earlier on this same connected device. Only the single owner
/// may cache it; callers must discard it on disconnect or a firmware change.
pub fn set_zone_rgb_checked<T: ReportTransport>(
    device: &mut Device<T>,
    details: &LedZoneDetails,
    rgb: [u8; 3],
) -> Result<(), Error> {
    let index = feature(device, 0x8070)
        .map_err(|error| Error::Context("0x8070 feature lookup", Box::new(error)))?;
    apply_zone_rgb(device, index, details, rgb)
}

fn apply_zone_rgb<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    details: &LedZoneDetails,
    rgb: [u8; 3],
) -> Result<(), Error> {
    // The effect index is not the effect ID: accept only fixed (ID 1).
    if !details
        .effects
        .iter()
        .any(|effect| effect.len() >= 4 && effect[2..4] == [0, 1])
    {
        return Err(Error::Protocol("fixed RGB effect unavailable"));
    }
    let zone = details.zone;
    // [zone, fixed mode, R, G, B, effect=0, reserved x6, persist=0].
    let mut payload = [0u8; 13];
    payload[0] = zone;
    payload[1] = 1;
    payload[2..5].copy_from_slice(&rgb);
    device
        .query_long(index, 3, &payload)
        .map_err(|error| Error::Context("0x8070 fn3 RAM-only RGB write", Box::new(error)))?;
    let reply = device
        .query(index, 14, &[zone])
        .map_err(|error| Error::Context("0x8070 fn14 RGB readback", Box::new(error)))?;
    if reply.len() < 5 || reply[0] != zone || reply[1] != 1 || reply[2..5] != rgb {
        return Err(Error::Protocol("LED effect readback mismatch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::VecDeque, io, time::Duration};

    struct Fake {
        sent: Vec<Vec<u8>>,
        replies: VecDeque<Option<Vec<u8>>>,
    }
    impl Fake {
        fn new(replies: &[(&[u8], bool)]) -> Self {
            let mut sid = 13u8;
            let replies = replies
                .iter()
                .map(|(data, long)| {
                    let request = sid;
                    sid = sid % 15 + 1;
                    let mut packet = vec![0; if *long { 20 } else { 7 }];
                    packet[..4].copy_from_slice(&[
                        if *long { 0x11 } else { 0x10 },
                        0xff,
                        data[0],
                        data[1] | request,
                    ]);
                    packet[4..4 + data.len() - 2].copy_from_slice(&data[2..]);
                    Some(packet)
                })
                .collect();
            Self {
                sent: Vec::new(),
                replies,
            }
        }
    }
    impl ReportTransport for Fake {
        fn send(&mut self, request: &[u8]) -> io::Result<()> {
            self.sent.push(request.to_vec());
            Ok(())
        }
        fn receive(&mut self, _: Duration) -> io::Result<Option<Vec<u8>>> {
            Ok(self.replies.pop_front().flatten())
        }
    }
    fn root(index: u8) -> (&'static [u8], bool) {
        match index {
            9 => (&[0, 0, 9], false),
            10 => (&[0, 0, 10], false),
            11 => (&[0, 0, 11], false),
            _ => unreachable!(),
        }
    }

    #[test]
    fn dpi_validates_and_verifies_exact_bytes() {
        let replies = [
            root(9),
            (&[9, 0, 1], false),
            (&[9, 0x10, 0, 0, 100, 0xe0, 50, 100, 0], true),
            (&[9, 0x20, 0, 0x06, 0x40, 0x03, 0xe8], true),
            root(9),
            (&[9, 0x30, 0, 0x06, 0x40], true),
            (&[9, 0x20, 0, 0x06, 0x40, 0x03, 0xe8], true),
        ];
        let mut device = Device::new(Fake::new(&replies));
        set_sensor_dpi(&mut device, 1600).unwrap();
        assert_eq!(
            device.transport.sent[5],
            [0x10, 0xff, 9, 0x33, 0, 0x06, 0x40]
        );
        assert_eq!(device.transport.sent[6], [0x10, 0xff, 9, 0x24, 0, 0, 0]);
        let mut device = Device::new(Fake::new(&replies[..4]));
        assert!(matches!(
            set_sensor_dpi(&mut device, 1625),
            Err(Error::Protocol(_))
        ));
        assert_eq!(device.transport.sent.len(), 4);
        let mut bad = replies;
        bad[6] = (&[9, 0x20, 0, 0x03, 0xe8, 0x03, 0xe8], true);
        let mut device = Device::new(Fake::new(&bad));
        assert!(matches!(
            set_sensor_dpi(&mut device, 1600),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn rate_bitmap_and_readback() {
        let replies = [
            root(10),
            (&[10, 0, 0x8b], false),
            (&[10, 0x10, 2], false),
            root(10),
            (&[10, 0x20], false),
            (&[10, 0x10, 1], false),
        ];
        let mut device = Device::new(Fake::new(&replies));
        set_report_rate(&mut device, 1).unwrap();
        assert_eq!(device.transport.sent[4], [0x10, 0xff, 10, 0x22, 1, 0, 0]);
        let mut device = Device::new(Fake::new(&replies[..3]));
        assert!(matches!(
            set_report_rate(&mut device, 3),
            Err(Error::Protocol(_))
        ));
        assert_eq!(device.transport.sent.len(), 3);

        let mut rejected = Fake::new(&replies[..5]);
        rejected.replies[4] = Some([&[0x11, 0xff, 0xff, 10, 0x22, 2][..], &[0; 14]].concat());
        let mut device = Device::new(rejected);
        let error = set_report_rate(&mut device, 2).unwrap_err();
        assert!(error
            .to_string()
            .contains("0x8060 fn2 volatile report-rate setter: HID++ device error 0x02"));
        assert_eq!(device.transport.sent.len(), 5);
    }

    #[test]
    fn prechecked_rgb_reuses_validated_descriptor_and_still_verifies_readback() {
        let details = LedZoneDetails {
            zone: 1,
            description: vec![1, 0, 0, 1, 0],
            effects: vec![vec![1, 0, 0, 1]],
            current: vec![1, 1, 1, 2, 3],
        };
        let replies = [
            root(11),
            (&[11, 0x30], false),
            (&[11, 0xe0, 1, 1, 10, 20, 30], true),
        ];
        let mut device = Device::new(Fake::new(&replies));
        set_zone_rgb_checked(&mut device, &details, [10, 20, 30]).unwrap();
        assert_eq!(device.transport.sent.len(), 3);
        assert_eq!(
            device.transport.sent[1][..9],
            [0x11, 0xff, 11, 0x3e, 1, 1, 10, 20, 30]
        );
        let mut invalid = details;
        invalid.effects.clear();
        let mut device = Device::new(Fake::new(&replies[..1]));
        assert!(set_zone_rgb_checked(&mut device, &invalid, [10, 20, 30]).is_err());
        assert_eq!(device.transport.sent.len(), 1);
    }

    #[test]
    fn led_errors_identify_the_failing_feature_function_before_retry() {
        let details = LedZoneDetails {
            zone: 1,
            description: vec![1, 0, 0, 1, 0],
            effects: vec![vec![1, 0, 0, 1]],
            current: vec![1, 1, 1, 2, 3],
        };
        let mut rgb = Fake::new(&[root(11), (&[11, 0x30], false)]);
        rgb.replies[1] = Some([&[0x11, 0xff, 0xff, 11, 0x3e, 2][..], &[0; 14]].concat());
        let mut device = Device::new(rgb);
        let error = set_zone_rgb_checked(&mut device, &details, [10, 20, 30]).unwrap_err();
        assert!(error
            .to_string()
            .contains("0x8070 fn3 RAM-only RGB write: HID++ device error 0x02"));
        assert_eq!(device.transport.sent.len(), 2);

        let mut indicator = Fake::new(&[
            (&[0, 0, 5], false),
            (&[5, 0, 2], false),
            (&[5, 0x30], false),
            (&[5, 0x20, 0], false),
            (&[5, 0x40], true),
        ]);
        indicator.replies[4] = Some([&[0x11, 0xff, 0xff, 5, 0x42, 2][..], &[0; 14]].concat());
        let mut device = Device::new(indicator);
        let error = ensure_dpi_led_on(&mut device).unwrap_err();
        assert!(error
            .to_string()
            .contains("0x1300 fn4 DPI LED state under ownership: HID++ device error 0x02"));
        assert_eq!(device.transport.sent.len(), 5);
    }

    #[test]
    fn led_ram_only_payload_and_readback() {
        let replies = [
            root(11),
            (&[11, 0, 2, 0, 3, 0, 0], true),
            root(11),
            (&[11, 0x10, 1, 0, 0, 2, 0], true),
            (&[11, 0xe0, 1, 1, 10, 20, 30], true),
            (&[11, 0x20, 1, 0, 0, 3, 0, 0, 0, 0], true),
            (&[11, 0x20, 1, 1, 0, 1, 0, 0, 0, 0], true),
            (&[11, 0x30], false),
            (&[11, 0xe0, 1, 1, 10, 20, 30], true),
        ];
        let mut device = Device::new(Fake::new(&replies));
        set_zone_rgb(&mut device, 1, [10, 20, 30]).unwrap();
        assert_eq!(
            device.transport.sent[7],
            [&[0x11, 0xff, 11, 0x35, 1, 1, 10, 20, 30][..], &[0; 11]].concat()
        );
        assert_eq!(device.transport.sent[8], [0x10, 0xff, 11, 0xe6, 1, 0, 0]);
        let mut device = Device::new(Fake::new(&replies[..2]));
        assert!(matches!(
            set_zone_rgb(&mut device, 2, [1, 2, 3]),
            Err(Error::Protocol(_))
        ));
        assert_eq!(device.transport.sent.len(), 2);
        let mut no_readback = replies;
        no_readback[4] = (&[11, 0xe0, 0, 1, 10, 20, 30], true);
        let mut device = Device::new(Fake::new(&no_readback));
        assert!(matches!(
            set_zone_rgb(&mut device, 1, [10, 20, 30]),
            Err(Error::Protocol("LED zone readback unavailable"))
        ));
        assert_eq!(device.transport.sent.len(), 5);
        let mut missing_ack = Fake::new(&replies[..8]);
        missing_ack.replies.push_back(None);
        let mut device = Device::new(missing_ack);
        assert!(matches!(
            set_zone_rgb(&mut device, 1, [10, 20, 30]),
            Err(Error::Context("0x8070 fn14 RGB readback", error))
                if matches!(*error, Error::Timeout)
        ));
        let mut device = Device::new(Fake::new(&replies[..2]));
        assert_eq!(led_zones(&mut device).unwrap(), (2, 0));
        let mut device = Device::new(Fake::new(&replies[..7]));
        let zone = led_zone_details(&mut device, 1).unwrap();
        assert_eq!(zone.zone, 1);
        assert_eq!(zone.description[3], 2);
        assert_eq!(zone.effects.len(), 2);
        assert_eq!(zone.effects[1][2..4], [0, 1]);
        assert_eq!(zone.current[1..5], [1, 10, 20, 30]);
        assert_eq!(device.transport.sent.len(), 7);
        let mut device = Device::new(Fake::new(&replies[..2]));
        assert!(matches!(
            led_zone_details(&mut device, 2),
            Err(Error::Protocol("LED zone out of range"))
        ));
        let mut oversized = replies;
        oversized[3] = (&[11, 0x10, 1, 0, 0, 17, 0], true);
        let mut device = Device::new(Fake::new(&oversized[..4]));
        assert!(matches!(
            led_zone_details(&mut device, 1),
            Err(Error::Protocol("LED zone descriptor"))
        ));
        assert_eq!(device.transport.sent.len(), 4);
    }

    struct OnboardFake {
        sent: Vec<Vec<u8>>,
        pages: [[u8; SECTOR_SIZE]; 3],
        mode: u8,
        active_page: u8,
        reject_selection: bool,
        dpi: u16,
        dpi_index: u8,
        unstable: bool,
        reads: usize,
        led: [u8; 9],
        owner: u8,
        rgb: [[u8; 3]; 2],
    }
    impl OnboardFake {
        fn new(stages: [u16; 5]) -> Self {
            let mut dir = [0xff; SECTOR_SIZE];
            dir[..10].copy_from_slice(&[0, 1, 1, 0, 0, 2, 0, 0, 0xff, 0xff]);
            super::super::profile::finalize_sector_crc(&mut dir);
            let mut profile = Profile::parse_format2(2, &[0; SECTOR_SIZE]).unwrap();
            for (i, dpi) in stages.iter().enumerate() {
                profile.set_dpi(i, *dpi).unwrap();
            }
            profile.finalize_crc();
            Self {
                sent: Vec::new(),
                pages: [dir, profile.serialize(), profile.serialize()],
                mode: 1,
                active_page: 1,
                reject_selection: false,
                dpi: stages[0],
                dpi_index: 0,
                unstable: false,
                reads: 0,
                led: [0, 0, 0, 3, 0, 0, 0, 0, 0],
                owner: 1,
                rgb: [[0; 3]; 2],
            }
        }
        fn wrote(&self) -> bool {
            self.sent.iter().any(|r| {
                matches!(
                    (r[2], r[3] >> 4),
                    (9, 3) | (12, 3 | 6 | 7 | 8 | 12) | (5, 3 | 5)
                )
            })
        }
    }
    impl ReportTransport for OnboardFake {
        fn send(&mut self, r: &[u8]) -> io::Result<()> {
            match (r[2], r[3] >> 4) {
                (9, 3) => self.dpi = u16::from_be_bytes([r[5], r[6]]),
                (12, 3) if !self.reject_selection => self.active_page = r[5],
                (5, 3) => self.owner = 0,
                (5, 5) => self.led.copy_from_slice(&r[4..13]),
                (11, 3) => self.rgb[usize::from(r[4])] = [r[6], r[7], r[8]],
                _ => {}
            }
            self.sent.push(r.to_vec());
            Ok(())
        }
        fn receive(&mut self, _: Duration) -> io::Result<Option<Vec<u8>>> {
            let r = self.sent.last().unwrap();
            let (index, func) = (r[2], r[3] >> 4);
            let mut reply = vec![0; if r[0] == 0x11 { 20 } else { 7 }];
            let mut data = Vec::new();
            match (index, func) {
                (0, 0) => data.push(match u16::from_be_bytes([r[4], r[5]]) {
                    0x8100 => 12,
                    0x2201 => 9,
                    0x8060 => 10,
                    0x1300 => 5,
                    0x8070 => 11,
                    _ => 0,
                }),
                (12, 0) => {
                    reply.resize(20, 0);
                    data.extend_from_slice(&[1, 2, 1, 2, 0, 11, 16, 0, 255, 10, 1]);
                }
                (12, 2) => data.push(self.mode),
                (12, 4) => data.extend_from_slice(&[0, self.active_page]),
                (12, 3) => {}
                (12, 11) => data.push(self.dpi_index),
                (12, 5) => {
                    reply.resize(20, 0);
                    let offset = u16::from_be_bytes([r[6], r[7]]) as usize;
                    data.extend_from_slice(&self.pages[usize::from(r[5])][offset..offset + 16]);
                    if r[5] == 0 && offset == 0 {
                        self.reads += 1;
                        if self.unstable && self.reads == 2 {
                            data[0] ^= 1;
                        }
                    }
                }
                (10, 0 | 1) => data.push(1),
                (9, 0) => data.push(1),
                (9, 1) => {
                    reply.resize(20, 0);
                    data.extend_from_slice(&[0, 0, 100, 0xe0, 50, 100, 0]);
                }
                (9, 2) => {
                    reply.resize(20, 0);
                    data.push(0);
                    data.extend_from_slice(&self.dpi.to_be_bytes());
                    data.extend_from_slice(&1600u16.to_be_bytes());
                }
                (9, 3) => {
                    reply.resize(20, 0);
                    data.push(0);
                    data.extend_from_slice(&self.dpi.to_be_bytes());
                }
                (5, 0) => data.push(2),
                (5, 4) => {
                    reply.resize(20, 0);
                    data.extend_from_slice(&self.led);
                }
                (5, 2) => data.push(self.owner),
                (5, 3 | 5) => {}
                (11, 3) => {}
                (11, 14) => {
                    reply.resize(20, 0);
                    data.push(r[4]);
                    data.push(1);
                    data.extend_from_slice(&self.rgb[usize::from(r[4])]);
                }
                _ => panic!("unexpected HID++ command {index}:{func}"),
            }
            let report_id = if reply.len() == 20 { 0x11 } else { 0x10 };
            reply[..4].copy_from_slice(&[report_id, 0xff, index, r[3]]);
            reply[4..4 + data.len()].copy_from_slice(&data);
            Ok(Some(reply))
        }
    }

    #[test]
    fn onboard_telemetry_checks_crc_stability_and_read_only_blocks() {
        let mut device = Device::new(OnboardFake::new([400, 800, 1600, 0, 0]));
        let state = onboard_telemetry(&mut device).unwrap();
        assert_eq!(
            (state.mode, state.active_page, state.current_dpi_index),
            (1, 1, 0)
        );
        assert_eq!(
            state.profiles,
            [OnboardProfileStage {
                page: 1,
                stages: [400, 800, 1600, 0, 0]
            }]
        );
        assert!(!device.transport.wrote());
        let reads: Vec<_> = device
            .transport
            .sent
            .iter()
            .filter(|r| r[2] == 12 && r[3] >> 4 == 5)
            .collect();
        assert_eq!(reads.len(), 64);
        assert!(reads
            .iter()
            .all(|r| r[5] <= 1 && u16::from_be_bytes([r[6], r[7]]) <= 239));
        for case in 0..3 {
            let mut fake = OnboardFake::new([400, 800, 0, 0, 0]);
            match case {
                0 => fake.pages[0][7] ^= 1,
                1 => fake.pages[1][3] ^= 1,
                _ => fake.unstable = true,
            }
            let mut device = Device::new(fake);
            assert!(onboard_telemetry(&mut device).is_err());
            assert!(!device.transport.wrote());
        }
    }

    fn sector_reads(device: &Device<OnboardFake>) -> usize {
        device
            .transport
            .sent
            .iter()
            .filter(|r| (r[2], r[3] >> 4) == (12, 5))
            .count()
    }

    fn complete_poll(device: &mut Device<OnboardFake>, mut poll: DeckPoll) -> DeckReading {
        for _ in 0..500 {
            let before = device.transport.sent.len();
            let result = poll.step(device).unwrap();
            assert_eq!(
                device.transport.sent.len(),
                before + 1,
                "one query per admission boundary"
            );
            if let Some(reading) = result {
                return reading;
            }
        }
        panic!("bounded full telemetry did not complete");
    }

    #[test]
    fn deck_poll_admits_checked_two_zone_rgb_between_queries_and_matches_explicit_status() {
        let mut device = Device::new(OnboardFake::new([400, 800, 1600, 0, 0]));
        let mut poll = DeckPoll::new(None, None);
        let details = |zone| LedZoneDetails {
            zone,
            description: vec![zone, 0, 0, 1, 0],
            effects: vec![vec![zone, 0, 0, 1]],
            current: vec![zone, 1, 0, 0, 0],
        };
        assert!(poll.step(&mut device).unwrap().is_none());
        let status_before = device.transport.sent.len();
        for zone in 0..2 {
            set_zone_rgb_checked(&mut device, &details(zone), [12, 34, 56]).unwrap();
        }
        assert_eq!(device.transport.sent.len(), status_before + 6);
        assert_eq!(device.transport.rgb, [[12, 34, 56]; 2]);
        let reading = complete_poll(&mut device, poll);
        let (supported, dpi) = sensor_dpi(&mut device).unwrap();
        let (rates, interval) = report_rate(&mut device).unwrap();
        let onboard = onboard_telemetry(&mut device).unwrap();
        assert_eq!(
            (
                reading.supported,
                reading.dpi,
                reading.rates,
                reading.interval,
                reading.onboard
            ),
            (supported, dpi, rates, interval, onboard)
        );
        assert!(!device
            .transport
            .sent
            .iter()
            .any(|r| (r[2], r[3] >> 4) == (12, 3)));
    }

    #[test]
    fn deck_poll_progresses_through_full_validation_under_sustained_rgb_admission() {
        let mut device = Device::new(OnboardFake::new([400, 800, 1600, 0, 0]));
        let mut poll = DeckPoll::new(None, None);
        let details = [0, 1].map(|zone| LedZoneDetails {
            zone,
            description: vec![zone, 0, 0, 1, 0],
            effects: vec![vec![zone, 0, 0, 1]],
            current: vec![zone, 1, 0, 0, 0],
        });
        let mut admitted = 0;
        let mut completed = false;
        for step in 0..200 {
            if step % 4 == 0 {
                for zone in &details {
                    set_zone_rgb_checked(&mut device, zone, [step as u8, 34, 56]).unwrap();
                }
                admitted += 1;
            }
            if poll.step(&mut device).unwrap().is_some() {
                completed = true;
                break;
            }
        }
        assert!(
            completed,
            "RGB admission must not starve a bounded full validation"
        );
        assert!(admitted > 10);
        assert_eq!(device.transport.rgb[0], device.transport.rgb[1]);
    }

    #[test]
    fn deck_poll_revalidates_changed_selectors_directory_and_reconnect() {
        let mut fake = OnboardFake::new([400, 800, 1600, 0, 0]);
        fake.pages[0][6] = 1;
        super::super::profile::finalize_sector_crc(&mut fake.pages[0]);
        fake.pages[2][3..5].copy_from_slice(&1200u16.to_le_bytes());
        super::super::profile::finalize_sector_crc(&mut fake.pages[2]);
        let mut device = Device::new(fake);
        let initial = complete_poll(&mut device, DeckPoll::new(None, None));
        let cache = initial.onboard.clone();
        let caps = (initial.supported.clone(), initial.rates);
        device.transport.sent.clear();
        let mut poll = DeckPoll::new(Some(cache.clone()), Some(caps.clone()));
        let mut headers = 0;
        let changed = loop {
            let previous = device.transport.sent.len();
            if let Some(reading) = poll.step(&mut device).unwrap() {
                break reading;
            }
            assert_eq!(device.transport.sent.len(), previous + 1);
            let sent = device.transport.sent.last().unwrap();
            if (sent[2], sent[3] >> 4) == (12, 5) {
                headers += 1;
                if headers == 2 {
                    device.transport.active_page = 2;
                }
            }
        };
        assert_eq!(changed.onboard.active_page, 2);
        assert_eq!(changed.onboard.profiles[1].stages[0], 1200);
        assert!(
            sector_reads(&device) >= 96,
            "changed selector forces full CRC validation"
        );

        device.transport.sent.clear();
        device.transport.pages[0][6] = 0;
        super::super::profile::finalize_sector_crc(&mut device.transport.pages[0]);
        let directory = complete_poll(
            &mut device,
            DeckPoll::new(Some(changed.onboard), Some(caps.clone())),
        );
        assert_eq!(directory.onboard.profiles.len(), 1);
        assert!(
            sector_reads(&device) >= 64,
            "changed directory forces full CRC validation"
        );

        device.transport.active_page = 1;
        let selected = complete_poll(
            &mut device,
            DeckPoll::new(Some(directory.onboard), Some(caps.clone())),
        );
        device.transport.sent.clear();
        device.transport.pages[1][3..5].copy_from_slice(&1600u16.to_le_bytes());
        super::super::profile::finalize_sector_crc(&mut device.transport.pages[1]);
        let profile = complete_poll(
            &mut device,
            DeckPoll::new(Some(selected.onboard), Some(caps.clone())),
        );
        assert_eq!(profile.onboard.profiles[0].stages[0], 1600);
        assert!(
            sector_reads(&device) >= 64,
            "changed profile header forces full CRC validation"
        );

        device.transport.mode = 3;
        let mut invalid = DeckPoll::new(Some(profile.onboard), Some(caps));
        assert!(matches!(
            (0..12).find_map(|_| invalid.step(&mut device).err()),
            Some(Error::Protocol("unknown onboard mode"))
        ));
        let mut reconnected = Device::new(OnboardFake::new([800, 1200, 1600, 0, 0]));
        let fresh = complete_poll(&mut reconnected, DeckPoll::new(None, None));
        assert_eq!(fresh.onboard.profiles[0].stages[0], 800);
        assert_eq!(fresh.dpi.current, 800);
        assert_eq!(sector_reads(&reconnected), 64);
    }

    #[test]
    fn deck_poll_rechecks_mode_and_index_after_cached_headers() {
        for changed_mode in [false, true] {
            let mut device = Device::new(OnboardFake::new([400, 800, 1600, 0, 0]));
            let initial = complete_poll(&mut device, DeckPoll::new(None, None));
            let mut poll = DeckPoll::new(
                Some(initial.onboard),
                Some((initial.supported, initial.rates)),
            );
            device.transport.sent.clear();
            for _ in 0..30 {
                assert!(poll.step(&mut device).unwrap().is_none());
                let sent = device.transport.sent.last().unwrap();
                if changed_mode && sector_reads(&device) == 2 {
                    device.transport.mode = 2;
                    break;
                }
                if !changed_mode && (sent[2], sent[3] >> 4) == (12, 11) {
                    device.transport.dpi_index = 1;
                    break;
                }
            }
            let result = complete_poll(&mut device, poll);
            assert_eq!(result.onboard.mode, if changed_mode { 2 } else { 1 });
            assert_eq!(
                result.onboard.current_dpi_index,
                if changed_mode { 0 } else { 1 }
            );
            assert!(
                sector_reads(&device) >= 66,
                "mid-scan change must force full validation: mode_change={changed_mode}, blocks={}",
                sector_reads(&device)
            );
        }
    }

    #[test]
    fn deck_poll_rejects_unstable_or_invalid_live_sectors_without_publishing() {
        for case in 0..3 {
            let mut fake = OnboardFake::new([400, 800, 0, 0, 0]);
            match case {
                0 => fake.pages[0][7] ^= 1,
                1 => fake.pages[1][3] ^= 1,
                _ => fake.unstable = true,
            }
            let mut device = Device::new(fake);
            let mut poll = DeckPoll::new(None, None);
            let mut error = None;
            for _ in 0..100 {
                match poll.step(&mut device) {
                    Ok(None) => {}
                    Ok(Some(_)) => panic!("unvalidated live telemetry published"),
                    Err(e) => {
                        error = Some(e);
                        break;
                    }
                }
            }
            assert!(error.is_some(), "case {case} must reject invalid telemetry");
        }
    }

    #[test]
    fn deck_cache_revalidates_live_state_directory_and_active_profile() {
        let mut fake = OnboardFake::new([400, 800, 1600, 0, 0]);
        fake.pages[0][6] = 1;
        super::super::profile::finalize_sector_crc(&mut fake.pages[0]);
        fake.pages[2][3..5].copy_from_slice(&1200u16.to_le_bytes());
        super::super::profile::finalize_sector_crc(&mut fake.pages[2]);
        let mut device = Device::new(fake);
        let mut cache = None;
        let initial = deck_onboard_telemetry(&mut device, &mut cache).unwrap();
        assert_eq!(initial.profiles.len(), 2);
        assert_eq!(sector_reads(&device), 96);
        device.transport.sent.clear();
        device.transport.dpi_index = 2;
        let current = deck_onboard_telemetry(&mut device, &mut cache).unwrap();
        assert_eq!(current.current_dpi_index, 2);
        assert_eq!(current.profiles, initial.profiles);
        assert_eq!(sector_reads(&device), 2);
        device.transport.dpi = 3200;
        assert_eq!(deck_sensor_dpi(&mut device).unwrap().current, 3200);
        assert_eq!(
            deck_report_rate(&mut device, ReportRates::parse(&[1]).unwrap()).unwrap(),
            1
        );
        assert_eq!(device.transport.sent.len(), 11); // seven state/header + four live DPI/rate queries
        assert!(deck_report_rate(&mut device, ReportRates::parse(&[2]).unwrap()).is_err());
        assert!(!device.transport.wrote());

        device.transport.sent.clear();
        device.transport.active_page = 2;
        let switched = deck_onboard_telemetry(&mut device, &mut cache).unwrap();
        assert_eq!(switched.active_page, 2);
        assert_eq!(switched.profiles[1].stages[0], 1200);
        assert_eq!(sector_reads(&device), 96);

        device.transport.sent.clear();
        device.transport.pages[2][3..5].copy_from_slice(&2400u16.to_le_bytes());
        super::super::profile::finalize_sector_crc(&mut device.transport.pages[2]);
        let changed = deck_onboard_telemetry(&mut device, &mut cache).unwrap();
        assert_eq!(changed.profiles[1].stages[0], 2400);
        assert!(sector_reads(&device) >= 96);

        device.transport.sent.clear();
        device.transport.pages[0][6] = 0;
        super::super::profile::finalize_sector_crc(&mut device.transport.pages[0]);
        let disabled = deck_onboard_telemetry(&mut device, &mut cache).unwrap();
        assert_eq!(disabled.profiles.len(), 1);
        assert!(disabled.profiles.iter().all(|profile| profile.page != 2));
        assert!(!device.transport.wrote());

        device.transport.mode = 2;
        assert_eq!(
            deck_onboard_telemetry(&mut device, &mut cache)
                .unwrap()
                .mode,
            2
        );
        device.transport.mode = 3;
        assert!(deck_onboard_telemetry(&mut device, &mut cache).is_err());
        assert!(cache.is_none());
        device.transport.mode = 1;
        let recovered = deck_onboard_telemetry(&mut device, &mut cache).unwrap();
        assert_eq!(recovered.mode, 1);
        device.transport.pages[0][6] = 1; // invalid CRC must not return the old cached directory
        assert!(deck_onboard_telemetry(&mut device, &mut cache).is_err());
        assert!(cache.is_none());
        assert!(!device.transport.wrote());

        let mut new_connection = Device::new(OnboardFake::new([800, 1600, 0, 0, 0]));
        assert_eq!(
            deck_onboard_telemetry(&mut new_connection, &mut cache)
                .unwrap()
                .profiles[0]
                .stages[0],
            800
        );
        assert_eq!(sector_reads(&new_connection), 64);
    }

    #[test]
    fn cycle_uses_only_temporary_dpi_and_fails_preflight() {
        let mut device = Device::new(OnboardFake::new([400, 800, 1600, 0, 0]));
        assert_eq!(cycle_dpi_stage(&mut device, 1).unwrap(), (1, 800));
        assert_eq!(cycle_dpi_stage(&mut device, 1).unwrap(), (2, 1600));
        assert_eq!(cycle_dpi_stage(&mut device, -1).unwrap(), (1, 800));
        assert_eq!(
            device
                .transport
                .sent
                .iter()
                .filter(|r| (r[2], r[3] >> 4) == (9, 3))
                .count(),
            3
        );
        assert!(device
            .transport
            .sent
            .iter()
            .all(|r| r[2] != 12 || !matches!(r[3] >> 4, 3 | 6 | 7 | 8 | 12)));
        for stages in [[1600, 0, 0, 0, 0], [400, 825, 1600, 0, 0]] {
            let mut device = Device::new(OnboardFake::new(stages));
            assert!(cycle_dpi_stage(&mut device, 1).is_err());
            assert!(!device.transport.wrote());
        }
        let mut device = Device::new(OnboardFake::new([400, 800, 0, 0, 0]));
        assert!(cycle_dpi_stage(&mut device, 0).is_err());
        assert!(device.transport.sent.is_empty());
        device.transport.mode = 2;
        assert!(cycle_dpi_stage(&mut device, 1).is_err());
        assert!(!device.transport.wrote());
    }

    #[test]
    fn profile_cycle_checks_enabled_bindings_and_readback_without_flash() {
        let mut fake = OnboardFake::new([400, 800, 1600, 0, 0]);
        let mut device = Device::new(fake);
        assert!(cycle_onboard_profile(&mut device).is_err());
        assert!(!device.transport.wrote());
        fake = OnboardFake::new([400, 800, 1600, 0, 0]);
        fake.pages[0][6] = 1;
        super::super::profile::finalize_sector_crc(&mut fake.pages[0]);
        fake.pages[2][3] = 0x40;
        super::super::profile::finalize_sector_crc(&mut fake.pages[2]);
        let mut device = Device::new(fake);
        assert_eq!(cycle_onboard_profile(&mut device).unwrap(), 2);
        assert_eq!(cycle_onboard_profile(&mut device).unwrap(), 1);
        assert!(device
            .transport
            .sent
            .iter()
            .filter(|r| (r[2], r[3] >> 4) == (12, 3))
            .all(|r| r[4] == 0 && matches!(r[5], 1 | 2) && r[6] == 0));
        assert!(device
            .transport
            .sent
            .iter()
            .all(|r| r[2] != 12 || !matches!(r[3] >> 4, 6 | 7 | 8 | 12)));
        let mut fake = OnboardFake::new([400, 800, 1600, 0, 0]);
        fake.pages[0][6] = 1;
        super::super::profile::finalize_sector_crc(&mut fake.pages[0]);
        fake.pages[2][32] = 1;
        super::super::profile::finalize_sector_crc(&mut fake.pages[2]);
        let mut device = Device::new(fake);
        assert!(matches!(
            cycle_onboard_profile(&mut device),
            Err(Error::Protocol("candidate profile changes button bindings"))
        ));
        assert!(!device.transport.wrote());
        device.transport.pages[2][32] = 0;
        super::super::profile::finalize_sector_crc(&mut device.transport.pages[2]);
        device.transport.reject_selection = true;
        assert!(matches!(
            cycle_onboard_profile(&mut device),
            Err(Error::Protocol("active profile selector readback mismatch"))
        ));
    }

    #[test]
    fn dpi_led_preserves_on_index_and_rejects_bad_preflight() {
        let mut device = Device::new(OnboardFake::new([400, 800, 0, 0, 0]));
        ensure_dpi_led_on(&mut device).unwrap();
        let set = device
            .transport
            .sent
            .iter()
            .find(|r| (r[2], r[3] >> 4) == (5, 5))
            .unwrap();
        assert_eq!(&set[4..13], &[0, 2, 0, 3, 0, 0, 0, 0, 0]);
        let mut fake = OnboardFake::new([400, 800, 0, 0, 0]);
        fake.led[0] = 1;
        let mut device = Device::new(fake);
        assert!(ensure_dpi_led_on(&mut device).is_err());
        assert!(!device
            .transport
            .sent
            .iter()
            .any(|r| (r[2], r[3] >> 4) == (5, 5)));

        let mut fake = OnboardFake::new([400, 800, 0, 0, 0]);
        fake.led[1..3].copy_from_slice(&[2, 0]);
        let mut device = Device::new(fake);
        ensure_dpi_led_on(&mut device).unwrap();
        assert!(!device
            .transport
            .sent
            .iter()
            .any(|r| (r[2], r[3] >> 4) == (5, 5)));
    }
}
