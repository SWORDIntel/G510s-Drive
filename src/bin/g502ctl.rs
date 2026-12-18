use g510::g502::features::{
    button_count, button_mapping, CurrentDpi, DeviceIdentity, FirmwareInfo, OnboardDescription,
    ReportRates, SupportedDpi,
};
use g510::g502::input::{
    find_keyboard_device, find_pointer_device, observe_buttons, ButtonObservation, PassiveInput,
};
use g510::g502::profile::{
    crc_ccitt, parse_directory, sector_crc_valid, BindingLayer, Profile, SECTOR_SIZE,
};
use g510::g502::r#macro::{decode_format1, references};
use g510::g502::runtime::{led_zone_details, led_zones};
use g510::g502::{find_device, Device, HidrawTransport, ReportTransport};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
#[cfg(test)]
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn feature<T: ReportTransport>(device: &mut Device<T>, id: u16) -> Result<u8, Box<dyn Error>> {
    device
        .feature_index(id)?
        .ok_or_else(|| invalid("required HID++ feature unavailable").into())
}

fn description<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
) -> Result<(Vec<u8>, OnboardDescription), Box<dyn Error>> {
    let raw = device.query(index, 0, &[])?;
    let parsed = OnboardDescription::parse(&raw)?;
    Ok((raw, parsed))
}

fn identity<T: ReportTransport>(
    device: &mut Device<T>,
) -> Result<(DeviceIdentity, Vec<FirmwareInfo>), Box<dyn Error>> {
    let index = feature(device, 0x0003)?;
    let device_info = DeviceIdentity::parse(&device.query(index, 0, &[])?)?;
    let mut firmware = Vec::with_capacity(usize::from(device_info.firmware_count));
    for entity in 0..device_info.firmware_count {
        firmware.push(FirmwareInfo::parse(&device.query(index, 1, &[entity])?)?);
    }
    Ok((device_info, firmware))
}

fn geometry(desc: OnboardDescription) -> io::Result<usize> {
    // shortcut: 32 sectors x 512 bytes; expand only for a verified larger device.
    if desc.memory_model != 1 || desc.sector_count > 32 || desc.sector_size > 512 {
        return Err(invalid("unsupported onboard memory model or geometry"));
    }
    Ok(usize::from(desc.sector_size))
}

fn read_page(
    mut read: impl FnMut(u16) -> Result<Vec<u8>, Box<dyn Error>>,
    size: usize,
) -> Result<Vec<u8>, Box<dyn Error>> {
    if !(16..=512).contains(&size) {
        return Err(invalid("invalid sector size").into());
    }
    let mut data = Vec::with_capacity(size);
    for pos in (0..size).step_by(16) {
        let offset = pos.min(size - 16);
        let block = read(offset as u16)?;
        if block.len() != 16 {
            return Err(invalid("sector read did not return 16 bytes").into());
        }
        let overlap = data.len().saturating_sub(offset);
        if data[offset..].get(..overlap) != Some(&block[..overlap]) {
            return Err(invalid("sector changed during read").into());
        }
        data.extend_from_slice(&block[overlap..]);
    }
    if data.len() != size {
        return Err(invalid("incomplete sector read").into());
    }
    Ok(data)
}

fn stable_page(
    mut read: impl FnMut(u16) -> Result<Vec<u8>, Box<dyn Error>>,
    size: usize,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let first = read_page(&mut read, size)?;
    if first != read_page(&mut read, size)? {
        return Err(invalid("sector changed between read passes").into());
    }
    Ok(first)
}

fn new_directory(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn backup_bank<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    memory_type: u8,
    count: u8,
    size: usize,
    destination: &Path,
) -> Result<BTreeMap<String, serde_json::Value>, Box<dyn Error>> {
    let mut pages = BTreeMap::new();
    for page in 0..count {
        let bytes = stable_page(
            |offset| {
                Ok(device.query_long(
                    index,
                    5,
                    &[memory_type, page, (offset >> 8) as u8, offset as u8],
                )?)
            },
            size,
        )?;
        let name = if memory_type == 0 {
            format!("page-{page:02}.bin")
        } else {
            format!("rom-page-{page:02}.bin")
        };
        write_file(&destination.join(&name), &bytes)?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let record = if memory_type == 0 {
            let erased = bytes.iter().all(|byte| *byte == 0xff);
            json!({"file": name, "sha256": hash, "erased": erased,
                   "crc_valid": if erased { None } else { Some(sector_crc_valid(&bytes)) }})
        } else {
            json!({"file": name, "sha256": hash})
        };
        pages.insert(page.to_string(), record);
        println!("{name} {size} bytes sha256 {hash}");
    }
    Ok(pages)
}

fn backup<T: ReportTransport>(
    device: &mut Device<T>,
    destination: &Path,
) -> Result<(), Box<dyn Error>> {
    let (major, minor) = device.protocol_version()?;
    let (identity, firmware) = identity(device)?;
    let index = feature(device, 0x8100)?;
    let (raw, desc) = description(device, index)?;
    let size = geometry(desc)?;
    if desc.rom_profile_count > 31 {
        return Err(invalid("unsupported ROM profile count").into());
    }
    new_directory(destination)?;
    let pages = backup_bank(device, index, 0, desc.sector_count, size, destination)?;
    let rom_pages = backup_bank(
        device,
        index,
        1,
        desc.rom_profile_count + 1,
        size,
        destination,
    )?;
    let directories = if desc.profile_format == 2 && size == SECTOR_SIZE {
        let writable = fs::read(destination.join("page-00.bin"))?;
        let rom = fs::read(destination.join("rom-page-00.bin"))?;
        Some(json!({
            "writable_valid": parse_directory(&writable, 0, desc.profile_count, desc.sector_count).is_ok(),
            "rom_valid": parse_directory(&rom, 1, desc.rom_profile_count, desc.rom_profile_count + 1).is_ok(),
        }))
    } else {
        None
    };
    let manifest = json!({
        "device_id": "046d:c08b", "hidpp_protocol": format!("{major}.{minor}"),
        "unit_id": format!("{:02x?}", identity.unit_id),
        "model_id": format!("{:02x?}", identity.model_id),
        "transport_bits": identity.transport_bits,
        "firmware": firmware.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "directory_integrity": directories,
        "description_hex": raw.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
        "profile_format": desc.profile_format, "macro_format": desc.macro_format,
        "profile_count": desc.profile_count, "rom_profile_count": desc.rom_profile_count,
        "button_count": desc.button_count, "sector_count": desc.sector_count,
        "sector_size": size, "pages": pages, "rom_pages": rom_pages,
    });
    File::open(destination)?.sync_all()?;
    let mut serialized = serde_json::to_vec_pretty(&manifest)?;
    serialized.push(b'\n');
    write_file(&destination.join("manifest.json"), &serialized)?;
    File::open(destination)?.sync_all()?;
    println!("backup complete: {}", destination.display());
    Ok(())
}

fn manifest_u8(manifest: &serde_json::Value, key: &str) -> io::Result<u8> {
    manifest[key]
        .as_u64()
        .and_then(|value| u8::try_from(value).ok())
        .ok_or_else(|| invalid("invalid backup geometry field"))
}

fn checked_bank(
    directory: &Path,
    records: &serde_json::Value,
    count: u8,
    writable: bool,
) -> Result<Vec<Vec<u8>>, Box<dyn Error>> {
    if records.as_object().map(|map| map.len()) != Some(usize::from(count)) {
        return Err(invalid("incomplete backup page map").into());
    }
    let mut pages = Vec::with_capacity(usize::from(count));
    for page in 0..count {
        let name = if writable {
            format!("page-{page:02}.bin")
        } else {
            format!("rom-page-{page:02}.bin")
        };
        let record = &records[page.to_string()];
        if record["file"].as_str() != Some(&name) {
            return Err(invalid("backup page name mismatch").into());
        }
        let bytes = fs::read(directory.join(name))?;
        if bytes.len() != SECTOR_SIZE
            || record["sha256"].as_str() != Some(&format!("{:x}", Sha256::digest(&bytes)))
        {
            return Err(invalid("backup page size or SHA-256 mismatch").into());
        }
        if writable {
            let erased = bytes.iter().all(|byte| *byte == 0xff);
            let crc_matches = if erased {
                record["crc_valid"].is_null()
            } else {
                record["crc_valid"].as_bool() == Some(sector_crc_valid(&bytes))
            };
            if record["erased"].as_bool() != Some(erased) || !crc_matches {
                return Err(invalid("backup page CRC/erasure metadata mismatch").into());
            }
        }
        pages.push(bytes);
    }
    Ok(pages)
}

/// Offline integrity and macro inspection only; never opens the HID++ endpoint.
fn inspect_backup(directory: &Path) -> Result<(usize, usize), Box<dyn Error>> {
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let writable_count = manifest_u8(&manifest, "sector_count")?;
    let rom_count = manifest_u8(&manifest, "rom_profile_count")?;
    let profile_count = manifest_u8(&manifest, "profile_count")?;
    let button_count = manifest_u8(&manifest, "button_count")?;
    if manifest["device_id"] != "046d:c08b"
        || manifest["sector_size"] != SECTOR_SIZE
        || manifest["profile_format"] != 2
        || manifest["macro_format"] != 1
        || writable_count == 0
        || writable_count > 32
        || rom_count == 0
        || rom_count >= 32
        || profile_count == 0
        || profile_count >= writable_count
        || button_count == 0
        || button_count > 16
    {
        return Err(invalid("unsupported backup identity or geometry").into());
    }
    let description = manifest["description_hex"]
        .as_str()
        .ok_or_else(|| invalid("missing onboard description"))?;
    if description.len() % 2 != 0 {
        return Err(invalid("invalid onboard description hex").into());
    }
    let raw: Vec<u8> = description
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .ok_or_else(|| invalid("invalid onboard description hex"))
        })
        .collect::<Result<_, _>>()?;
    let desc = OnboardDescription::parse(&raw)?;
    if desc.memory_model != 1
        || desc.profile_format != 2
        || desc.macro_format != 1
        || desc.sector_count != writable_count
        || desc.rom_profile_count != rom_count
        || desc.profile_count != profile_count
        || desc.button_count != button_count
        || usize::from(desc.sector_size) != SECTOR_SIZE
    {
        return Err(invalid("onboard description differs from backup manifest").into());
    }
    let writable = checked_bank(directory, &manifest["pages"], writable_count, true)?;
    let rom = checked_bank(directory, &manifest["rom_pages"], rom_count + 1, false)?;
    // ROM directory page 0 also stores firmware metadata; its tail is not a writable CRC.
    if !sector_crc_valid(&writable[0]) {
        return Err(invalid("writable directory CRC mismatch").into());
    }
    let entries = parse_directory(&writable[0], 0, profile_count, writable_count)?;
    parse_directory(&rom[0], 1, rom_count, rom_count + 1)?;
    if manifest["directory_integrity"]["writable_valid"] != true
        || manifest["directory_integrity"]["rom_valid"] != true
    {
        return Err(invalid("backup directory integrity flag mismatch").into());
    }
    let mut profiles = 0;
    let mut macros = 0;
    for entry in entries.iter().filter(|entry| entry.enabled) {
        let profile = Profile::parse_format2(2, &writable[usize::from(entry.page)])?;
        profile.validate_crc()?;
        profiles += 1;
        for reference in
            references(&profile, button_count).map_err(|_| invalid("invalid macro binding"))?
        {
            let steps = decode_format1(&writable, reference)
                .map_err(|_| invalid("invalid referenced macro sector"))?;
            println!(
                "profile page {} {:?} slot {} macro: {steps:?}",
                entry.page, reference.layer, reference.slot
            );
            macros += 1;
        }
    }
    Ok((profiles, macros))
}

fn profile_lines(
    profile: &Profile,
    page: u8,
    enabled: bool,
    buttons: u8,
) -> Result<Vec<String>, Box<dyn Error>> {
    let stages: Vec<_> = (0..5)
        .map(|slot| profile.dpi(slot))
        .collect::<Result<_, _>>()?;
    let mut lines = vec![format!(
        "page {page} enabled={enabled} name={:?} rate={}ms DPI={stages:?} default={} shifted={}",
        profile.name().unwrap_or_else(|_| "<invalid UTF-16>".into()),
        profile.report_interval_ms(),
        profile.default_dpi_index(),
        profile.shifted_dpi_index(),
    )];
    for layer in [BindingLayer::Normal, BindingLayer::Alternate] {
        for slot in 0..usize::from(buttons) {
            let binding = profile.binding(layer, slot)?;
            lines.push(format!(
                "  {layer:?} binding slot {}: {binding:02x?}",
                slot + 1
            ));
        }
    }
    for zone in 0..2 {
        lines.push(format!(
            "  LED zone {zone}: {:02x?}",
            profile.led_effect(zone)?
        ));
    }
    Ok(lines)
}

/// Offline, hash-verified view; unknown binding and LED payloads stay opaque.
fn show_backup(directory: &Path) -> Result<(), Box<dyn Error>> {
    inspect_backup(directory)?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let count = manifest_u8(&manifest, "sector_count")?;
    let buttons = manifest_u8(&manifest, "button_count")?;
    let profiles = manifest_u8(&manifest, "profile_count")?;
    let writable = checked_bank(directory, &manifest["pages"], count, true)?;
    for entry in parse_directory(&writable[0], 0, profiles, count)? {
        let bytes = &writable[usize::from(entry.page)];
        match Profile::parse_format2(2, bytes) {
            Ok(profile) => {
                profile.validate_crc()?;
                for line in profile_lines(&profile, entry.page, entry.enabled, buttons)? {
                    println!("{line}");
                }
            }
            Err(error) if !entry.enabled && sector_crc_valid(bytes) => {
                println!(
                    "page {} enabled=false: raw CRC-valid sector (typed parser: {error})",
                    entry.page
                );
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn compare_bank(
    expected: &[Vec<u8>],
    memory_type: u8,
    mut read: impl FnMut(u8, u8, u16) -> Result<Vec<u8>, Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    for (page, original) in expected.iter().enumerate() {
        let page = u8::try_from(page).map_err(|_| invalid("backup page index overflow"))?;
        let current = stable_page(|offset| read(memory_type, page, offset), original.len())?;
        if &current != original {
            return Err(invalid("connected device differs from backed-up sector").into());
        }
    }
    Ok(())
}

/// Read-only live preflight: a match does not authorize a write or prove restoration is safe.
fn matching_device<T: ReportTransport>(
    device: &mut Device<T>,
    manifest: &serde_json::Value,
) -> Result<(u8, OnboardDescription), Box<dyn Error>> {
    let (identity, firmware) = identity(device)?;
    if manifest["unit_id"] != format!("{:02x?}", identity.unit_id)
        || manifest["model_id"] != format!("{:02x?}", identity.model_id)
        || manifest["transport_bits"] != identity.transport_bits
        || manifest["firmware"]
            != json!(firmware.iter().map(ToString::to_string).collect::<Vec<_>>())
    {
        return Err(invalid("connected device identity differs from backup").into());
    }
    let (major, minor) = device.protocol_version()?;
    if manifest["hidpp_protocol"] != format!("{major}.{minor}") {
        return Err(invalid("connected HID++ version differs from backup").into());
    }
    let index = feature(device, 0x8100)?;
    let (raw, desc) = description(device, index)?;
    if manifest["description_hex"]
        != raw
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
        || geometry(desc)? != SECTOR_SIZE
        || desc.sector_count != manifest_u8(manifest, "sector_count")?
        || desc.rom_profile_count != manifest_u8(manifest, "rom_profile_count")?
    {
        return Err(invalid("connected onboard geometry differs from backup").into());
    }
    Ok((index, desc))
}

fn compare_backup<T: ReportTransport>(
    device: &mut Device<T>,
    directory: &Path,
) -> Result<(), Box<dyn Error>> {
    inspect_backup(directory)?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let (index, desc) = matching_device(device, &manifest)?;
    let writable = checked_bank(directory, &manifest["pages"], desc.sector_count, true)?;
    let rom = checked_bank(
        directory,
        &manifest["rom_pages"],
        desc.rom_profile_count + 1,
        false,
    )?;
    let mut read = |memory_type, page, offset: u16| {
        Ok(device.query_long(
            index,
            5,
            &[memory_type, page, (offset >> 8) as u8, offset as u8],
        )?)
    };
    compare_bank(&writable, 0, &mut read)?;
    compare_bank(&rom, 1, &mut read)?;
    Ok(())
}

fn writable_page<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    page: u8,
) -> Result<Vec<u8>, Box<dyn Error>> {
    stable_page(
        |offset| Ok(device.query_long(index, 5, &[0, page, (offset >> 8) as u8, offset as u8])?),
        SECTOR_SIZE,
    )
}

fn confirm_spare_inactive<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    directory: &[u8],
) -> Result<(), Box<dyn Error>> {
    if writable_page(device, index, 0)? != directory
        || device.query(index, 2, &[])?.first() != Some(&1)
        || device.query(index, 4, &[])?.get(..2) != Some(&[0, 1][..])
    {
        return Err(invalid("spare directory, onboard mode or active page changed").into());
    }
    Ok(())
}

/// HID++ Onboard Profiles 0x8100: address (6), 16-byte blocks (7), commit (8).
/// A failed/absent ACK is ambiguous: callers must re-discover and read back before recovery.
fn write_writable_sector<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    page: u8,
    sector: &[u8; SECTOR_SIZE],
) -> Result<(), Box<dyn Error>> {
    if page == 0 || !sector_crc_valid(sector) {
        return Err(invalid("unsafe profile sector write").into());
    }
    write_writable_sector_unchecked(device, index, page, sector)
}

/// Raw sector write with the CRC precondition only. Page 0 (the profile directory)
/// is the one sector whose corruption leaves the firmware no valid profile, so the
/// only caller is `enable_spare_profile`, which proves the one-flag delta first.
fn write_writable_sector_unchecked<T: ReportTransport>(
    device: &mut Device<T>,
    index: u8,
    page: u8,
    sector: &[u8; SECTOR_SIZE],
) -> Result<(), Box<dyn Error>> {
    if !sector_crc_valid(sector) {
        return Err(invalid("unsafe profile sector write").into());
    }
    device.query_long(index, 6, &[0, page, 0, 0, 0, SECTOR_SIZE as u8])?;
    for chunk in sector.chunks(16) {
        let mut data = [0u8; 16];
        data[..chunk.len()].copy_from_slice(chunk);
        device.query_long(index, 7, &data)?;
    }
    device.query(index, 8, &[])?;
    Ok(())
}

fn reconnect_matching(
    manifest: &serde_json::Value,
) -> Result<(Device<HidrawTransport>, u8), Box<dyn Error>> {
    let mut last = String::new();
    // shortcut: 20 x 200 ms reconnect probes; extend if this firmware needs a longer USB reboot.
    for _ in 0..20 {
        let attempt = (|| {
            let mut device = Device::new(HidrawTransport::open(&find_device()?)?);
            let (index, _) = matching_device(&mut device, manifest)?;
            Ok::<_, Box<dyn Error>>((device, index))
        })();
        match attempt {
            Ok(found) => return Ok(found),
            Err(error) => last = error.to_string(),
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err(io::Error::new(
        io::ErrorKind::NotConnected,
        format!("matching G502 did not reconnect: {last}"),
    )
    .into())
}

fn service_inactive(output: &std::process::Output) -> bool {
    output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "inactive"
}

/// Fail closed if either known competing configuration client is active or its state is unknown.
/// This is a preflight, not a cross-process HID++ lock: callers must still coordinate ownership.
fn known_clients_stopped() -> Result<(), Box<dyn Error>> {
    for (user, unit) in [(false, "ratbagd.service"), (true, "g510-g502-deck.service")] {
        let mut command = Command::new("systemctl");
        if user {
            command.arg("--user");
        }
        let result = command
            .args(["show", "--property=ActiveState", "--value", unit])
            .output()?;
        if !service_inactive(&result) {
            return Err(io::Error::other(format!(
                "stop {unit} and verify it is inactive before any G502 profile write"
            ))
            .into());
        }
    }
    Ok(())
}

/// Explicit one-shot hardware experiment. The caller owns service coordination; no profile
/// activation, button change, mode switch or LED write is performed.
fn test_spare_profile(
    mut device: Device<HidrawTransport>,
    directory: &Path,
) -> Result<(), Box<dyn Error>> {
    known_clients_stopped()?;
    backup(&mut device, directory)?;
    compare_backup(&mut device, directory)?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let (index, desc) = matching_device(&mut device, &manifest)?;
    if desc.profile_count != 5 || desc.sector_count != 16 || desc.sector_size != SECTOR_SIZE as u16
    {
        return Err(invalid("spare test requires observed G502 profile geometry").into());
    }
    let pages = checked_bank(directory, &manifest["pages"], desc.sector_count, true)?;
    let entries = parse_directory(&pages[0], 0, desc.profile_count, desc.sector_count)?;
    if entries.len() < 2
        || entries[0].page != 1
        || !entries[0].enabled
        || entries[1].page != 2
        || entries[1].enabled
    {
        return Err(invalid("expected active page 1 and disabled spare page 2").into());
    }
    let mode = device.query(index, 2, &[])?;
    let active = device.query(index, 4, &[])?;
    if mode.first() != Some(&1) || active.get(..2) != Some(&[0, 1][..]) {
        return Err(
            invalid("mouse must remain in onboard mode with writable page 1 active").into(),
        );
    }
    let dpi_index = feature(&mut device, 0x2201)?;
    let dpi_before = CurrentDpi::parse(&device.query(dpi_index, 2, &[0])?)?;
    let supported = SupportedDpi::parse(&device.query(dpi_index, 1, &[0])?)?;
    let rate_index = feature(&mut device, 0x8060)?;
    let rate_before = device.query(rate_index, 1, &[])?;
    let rates = ReportRates::parse(&device.query(rate_index, 0, &[])?)?;
    let original = Profile::parse_format2(desc.profile_format, &pages[2])?;
    original.validate_crc()?;
    if original.dpi(1)? != 800
        || original.default_dpi_index() == 1
        || original.shifted_dpi_index() == 1
        || !supported.supports(850)
    {
        return Err(invalid("spare page 2 differs from the expected safe DPI-slot layout").into());
    }
    let mut proposed = original.clone();
    proposed.set_dpi(1, 850)?;
    proposed.finalize_crc();
    proposed.validate_settings_delta(&original, &supported, rates)?;
    let planned = proposed.ready_to_write()?;
    let original_bytes = original.serialize();
    write_file(&directory.join("planned-page-02.bin"), &planned)?;
    write_file(
        &directory.join("test-preflight.json"),
        &serde_json::to_vec_pretty(&json!({
            "page": 2, "slot": 1, "old_dpi": 800, "test_dpi": 850,
            "original_sha256": format!("{:x}", Sha256::digest(original_bytes)),
            "planned_sha256": format!("{:x}", Sha256::digest(planned)),
            "active": active[..2], "mode": mode[0], "dpi": dpi_before.current,
        }))?,
    )?;
    File::open(directory)?.sync_all()?;
    // Verify the targeted page immediately before the first write, after all file preflight.
    if writable_page(&mut device, index, 2)? != original_bytes {
        return Err(invalid("spare sector changed after backup; no write sent").into());
    }
    write_file(
        &directory.join("write-started"),
        b"page 2 planned; restoration required if different from page-02.bin\n",
    )?;
    File::open(directory)?.sync_all()?;
    confirm_spare_inactive(&mut device, index, &pages[0])?;
    known_clients_stopped()?;
    let test_write = write_writable_sector(&mut device, index, 2, &planned);
    drop(device);
    let (mut device, mut index) = reconnect_matching(&manifest)?;
    let observed = writable_page(&mut device, index, 2)?;
    let test_verified = test_write.is_ok() && observed == planned;
    if observed != original_bytes {
        // Restore even after a failed write/ACK: the write may already have taken effect.
        let mut restored = false;
        for _ in 0..2 {
            confirm_spare_inactive(&mut device, index, &pages[0])?;
            known_clients_stopped()?;
            let result = write_writable_sector(&mut device, index, 2, &original_bytes);
            drop(device);
            (device, index) = reconnect_matching(&manifest)?;
            let current = writable_page(&mut device, index, 2)?;
            if current == original_bytes {
                restored = true;
                break;
            }
            eprintln!("spare page restore attempt failed ({result:?}); retrying once");
        }
        if !restored {
            return Err(invalid(
                "spare page restoration not verified; keep competing clients stopped",
            )
            .into());
        }
    }
    compare_backup(&mut device, directory)?;
    confirm_spare_inactive(&mut device, index, &pages[0])?;
    let dpi_after = feature(&mut device, 0x2201)?;
    let rate_after = feature(&mut device, 0x8060)?;
    if device.query(index, 2, &[])? != mode
        || device.query(index, 4, &[])? != active
        || CurrentDpi::parse(&device.query(dpi_after, 2, &[0])?)? != dpi_before
        || device.query(rate_after, 1, &[])? != rate_before
    {
        return Err(invalid(
            "mode/profile/DPI/rate changed during test; inspect before resuming clients",
        )
        .into());
    }
    write_file(
        &directory.join("test-result.json"),
        &serde_json::to_vec_pretty(&json!({
            "write_acknowledged": test_write.is_ok(),
            "test_sector_readback_verified": test_verified,
            "original_sector_restored": true,
            "all_backup_sectors_restored": true,
            "mode_active_dpi_rate_unchanged": true,
        }))?,
    )?;
    if let Err(error) = test_write {
        return Err(
            io::Error::other(format!("test write failed but backup restored: {error}")).into(),
        );
    }
    if !test_verified {
        return Err(invalid("test write was not observed, but backup restored").into());
    }
    println!(
        "spare page 2 test write verified and original backup restored; no profile activation"
    );
    Ok(())
}

/// Build the directory image that enables or disables one writable profile slot. Only
/// the enabled flag of `slot` (1-based) and the trailing CRC may change; every other
/// byte, including all page numbers, is preserved.
fn directory_with_slot_state(
    original: &[u8; SECTOR_SIZE],
    profile_count: u8,
    sector_count: u8,
    slot: usize,
    enabled: bool,
) -> Result<[u8; SECTOR_SIZE], Box<dyn Error>> {
    let entries = parse_directory(original, 0, profile_count, sector_count)?;
    if !sector_crc_valid(original) {
        return Err(invalid("directory sector has an invalid CRC; refusing to build a write image").into());
    }
    if slot == 0 || slot > entries.len() {
        return Err(invalid("profile slot is outside the directory").into());
    }
    let entry = &entries[slot - 1];
    if entry.enabled == enabled {
        return Err(
            invalid(if enabled {
                "profile slot is already enabled"
            } else {
                "profile slot is already disabled"
            })
            .into(),
        );
    }
    if !enabled && entries.iter().filter(|entry| entry.enabled).count() <= 1 {
        return Err(invalid("refusing to disable the last enabled profile").into());
    }
    let mut proposed = *original;
    let flag = (slot - 1) * 4 + 2;
    let expected = if enabled { 0 } else { 1 };
    if original[flag] != expected {
        return Err(invalid(if enabled {
            "disabled profile flag is not zero"
        } else {
            "enabled profile flag is not one"
        })
        .into());
    }
    proposed[flag] = if enabled { 1 } else { 0 };
    let crc = crc_ccitt(&proposed[..SECTOR_SIZE - 2]);
    proposed[SECTOR_SIZE - 2..].copy_from_slice(&crc.to_be_bytes());
    let changed: Vec<usize> = (0..SECTOR_SIZE)
        .filter(|&i| original[i] != proposed[i])
        .collect();
    if changed != [flag, SECTOR_SIZE - 2, SECTOR_SIZE - 1] {
        return Err(invalid("directory delta is not exactly one flag and its CRC").into());
    }
    Ok(proposed)
}

/// Enable or disable the spare page (slot 2) by flipping exactly one directory flag.
/// This is the only path that writes page 0: it takes a fresh backup, proves the live
/// directory is byte-identical, writes, reads back, and restores the original directory
/// if the readback is not the planned image. It never activates a profile or changes
/// the active page, DPI, report rate, buttons or LEDs, and refuses to disable the last
/// enabled profile.
fn set_spare_profile_enabled<T: ReportTransport>(
    mut device: Device<T>,
    directory: &Path,
    enable: bool,
) -> Result<(), Box<dyn Error>> {
    known_clients_stopped()?;
    backup(&mut device, directory)?;
    compare_backup(&mut device, directory)?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let (index, desc) = matching_device(&mut device, &manifest)?;
    if desc.profile_count != 5 || desc.sector_count != 16 || desc.sector_size != SECTOR_SIZE as u16
    {
        return Err(invalid("spare profile edit requires observed G502 profile geometry").into());
    }
    let pages = checked_bank(directory, &manifest["pages"], desc.sector_count, true)?;
    let original: [u8; SECTOR_SIZE] = pages[0]
        .clone()
        .try_into()
        .map_err(|_| invalid("directory sector has unexpected length"))?;
    let entries = parse_directory(&original, 0, desc.profile_count, desc.sector_count)?;
    let expected_page2 = !enable;
    if entries.len() < 2
        || entries[0].page != 1
        || !entries[0].enabled
        || entries[1].page != 2
        || entries[1].enabled != expected_page2
    {
        return Err(invalid(if enable {
            "expected enabled page 1 and disabled page 2"
        } else {
            "expected enabled page 1 and enabled page 2"
        })
        .into());
    }
    // Page 2 must be a real profile before the firmware is told it may boot into it.
    let spare = Profile::parse_format2(desc.profile_format, &pages[2])?;
    spare.validate_crc()?;
    let mode = device.query(index, 2, &[])?;
    let active = device.query(index, 4, &[])?;
    if mode.first() != Some(&1) || active.get(..2) != Some(&[0, 1][..]) {
        return Err(
            invalid("mouse must remain in onboard mode with writable page 1 active").into(),
        );
    }
    let proposed = directory_with_slot_state(
        &original,
        desc.profile_count,
        desc.sector_count,
        2,
        enable,
    )?;
    let preflight_name = if enable {
        "enable-preflight.json"
    } else {
        "disable-preflight.json"
    };
    let result_name = if enable {
        "enable-result.json"
    } else {
        "disable-result.json"
    };
    write_file(&directory.join("planned-page-00.bin"), &proposed)?;
    write_file(
        &directory.join(preflight_name),
        &serde_json::to_vec_pretty(&json!({
            "target": "directory page 0 slot 2 (page 2)",
            "enable": enable,
            "original_sha256": format!("{:x}", Sha256::digest(original)),
            "planned_sha256": format!("{:x}", Sha256::digest(proposed)),
            "active": active[..2], "mode": mode[0],
        }))?,
    )?;
    File::open(directory)?.sync_all()?;
    if writable_page(&mut device, index, 0)? != original {
        return Err(invalid("directory changed after backup; no write sent").into());
    }
    write_file(
        &directory.join("write-started"),
        b"page 0 directory planned; restoration required if different from writable-page-00.bin\n",
    )?;
    File::open(directory)?.sync_all()?;
    known_clients_stopped()?;
    let write = write_writable_sector_unchecked(&mut device, index, 0, &proposed);
    drop(device);
    let (mut device, mut index) = reconnect_matching(&manifest)?;
    let observed: [u8; SECTOR_SIZE] = writable_page(&mut device, index, 0)?
        .try_into()
        .map_err(|_| invalid("directory readback has unexpected length"))?;
    let verified = write.is_ok() && observed == proposed;
    if observed != proposed {
        let mut restored = false;
        for _ in 0..2 {
            known_clients_stopped()?;
            let result = write_writable_sector_unchecked(&mut device, index, 0, &original);
            drop(device);
            (device, index) = reconnect_matching(&manifest)?;
            let current = writable_page(&mut device, index, 0)?;
            if current == original {
                restored = true;
                break;
            }
            eprintln!("directory restore attempt failed ({result:?}); retrying once");
        }
        if !restored {
            return Err(invalid(
                "directory restoration not verified; keep competing clients stopped",
            )
            .into());
        }
    }
    if device.query(index, 2, &[])? != mode || device.query(index, 4, &[])? != active {
        return Err(invalid(
            "mode or active profile changed during directory write; inspect before resuming clients",
        )
        .into());
    }
    let current_slot_enabled = if verified { enable } else { !enable };
    write_file(
        &directory.join(result_name),
        &serde_json::to_vec_pretty(&json!({
            "write_acknowledged": write.is_ok(),
            "directory_readback_verified": verified,
            "slot_2_enabled": current_slot_enabled,
            "active_profile_unchanged": true,
        }))?,
    )?;
    if let Err(error) = write {
        return Err(
            io::Error::other(format!("directory write failed: {error}")).into(),
        );
    }
    if !verified {
        return Err(invalid("directory write was not observed; original restored").into());
    }
    println!(
        "directory slot 2 {} and verified; active profile unchanged (still page 1)",
        if enable { "enabled" } else { "disabled" }
    );
    Ok(())
}

fn enable_spare_profile<T: ReportTransport>(
    device: Device<T>,
    directory: &Path,
) -> Result<(), Box<dyn Error>> {
    set_spare_profile_enabled(device, directory, true)
}

fn disable_spare_profile<T: ReportTransport>(
    device: Device<T>,
    directory: &Path,
) -> Result<(), Box<dyn Error>> {
    set_spare_profile_enabled(device, directory, false)
}

/// Copy one button binding from the active profile onto the same slot of the inactive
/// spare page, so switching profiles keeps the button's behaviour. Uses the guarded
/// page != 0 write path: fresh backup, live-sector equality, readback and automatic
/// restoration of the original sector. Never changes the directory, the active page or
/// any setting other than that one binding.
fn copy_binding_to_spare<T: ReportTransport>(
    mut device: Device<T>,
    directory: &Path,
    slot: usize,
) -> Result<(), Box<dyn Error>> {
    known_clients_stopped()?;
    backup(&mut device, directory)?;
    compare_backup(&mut device, directory)?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let (index, desc) = matching_device(&mut device, &manifest)?;
    if desc.profile_count != 5 || desc.sector_count != 16 || desc.sector_size != SECTOR_SIZE as u16
    {
        return Err(invalid("spare binding copy requires observed G502 profile geometry").into());
    }
    let pages = checked_bank(directory, &manifest["pages"], desc.sector_count, true)?;
    let original_bytes: [u8; SECTOR_SIZE] = pages[2]
        .clone()
        .try_into()
        .map_err(|_| invalid("spare sector has unexpected length"))?;
    let mut proposed = Profile::parse_format2(desc.profile_format, &original_bytes)?;
    proposed.validate_crc()?;
    let active = Profile::parse_format2(desc.profile_format, &pages[1])?;
    active.validate_crc()?;
    let source = active.binding(BindingLayer::Normal, slot)?;
    let previous = proposed.binding(BindingLayer::Normal, slot)?;
    if previous == source {
        return Err(invalid("spare binding already matches the active profile; nothing to write").into());
    }
    proposed.set_binding(BindingLayer::Normal, slot, source)?;
    proposed.finalize_crc();
    let planned = proposed.ready_to_write()?;
    // Exactly the binding and its CRC may change; anything else means the parser
    // normalised bytes we did not intend to edit.
    let offset = 32 + 4 * slot;
    let expected: Vec<usize> = (offset..offset + 4)
        .chain([SECTOR_SIZE - 2, SECTOR_SIZE - 1])
        .collect();
    let changed: Vec<usize> = (0..SECTOR_SIZE)
        .filter(|&i| original_bytes[i] != planned[i])
        .collect();
    if changed != expected {
        return Err(invalid("binding copy delta is not exactly one slot and its CRC").into());
    }
    let mode = device.query(index, 2, &[])?;
    let active_page = device.query(index, 4, &[])?;
    if mode.first() != Some(&1) || active_page.get(..2) != Some(&[0, 1][..]) {
        return Err(
            invalid("mouse must remain in onboard mode with writable page 1 active").into(),
        );
    }
    write_file(&directory.join("planned-page-02.bin"), &planned)?;
    write_file(
        &directory.join("binding-preflight.json"),
        &serde_json::to_vec_pretty(&json!({
            "page": 2, "slot": slot, "layer": "normal",
            "from": format!("{:02x?}", previous),
            "binding": format!("{:02x?}", source),
            "original_sha256": format!("{:x}", Sha256::digest(original_bytes)),
            "planned_sha256": format!("{:x}", Sha256::digest(planned)),
            "active": active_page[..2], "mode": mode[0],
        }))?,
    )?;
    File::open(directory)?.sync_all()?;
    if writable_page(&mut device, index, 2)? != original_bytes {
        return Err(invalid("spare sector changed after backup; no write sent").into());
    }
    write_file(
        &directory.join("write-started"),
        b"page 2 planned; restoration required if different from page-02.bin\n",
    )?;
    File::open(directory)?.sync_all()?;
    confirm_spare_inactive(&mut device, index, &pages[0])?;
    known_clients_stopped()?;
    let write = write_writable_sector(&mut device, index, 2, &planned);
    drop(device);
    let (mut device, mut index) = reconnect_matching(&manifest)?;
    let observed = writable_page(&mut device, index, 2)?;
    let verified = write.is_ok() && observed == planned;
    if observed != planned {
        let mut restored = false;
        for _ in 0..2 {
            confirm_spare_inactive(&mut device, index, &pages[0])?;
            known_clients_stopped()?;
            let result = write_writable_sector(&mut device, index, 2, &original_bytes);
            drop(device);
            (device, index) = reconnect_matching(&manifest)?;
            if writable_page(&mut device, index, 2)? == original_bytes {
                restored = true;
                break;
            }
            eprintln!("spare page restore attempt failed ({result:?}); retrying once");
        }
        if !restored {
            return Err(invalid(
                "spare page restoration not verified; keep competing clients stopped",
            )
            .into());
        }
    }
    if device.query(index, 2, &[])? != mode || device.query(index, 4, &[])? != active_page {
        return Err(invalid(
            "mode or active profile changed during binding copy; inspect before resuming clients",
        )
        .into());
    }
    write_file(
        &directory.join("binding-result.json"),
        &serde_json::to_vec_pretty(&json!({
            "write_acknowledged": write.is_ok(),
            "sector_readback_verified": verified,
            "binding": format!("{:02x?}", source),
            "active_profile_unchanged": true,
        }))?,
    )?;
    if let Err(error) = write {
        return Err(io::Error::other(format!("binding copy failed: {error}")).into());
    }
    if !verified {
        return Err(invalid("binding copy was not observed; original restored").into());
    }
    println!("spare page 2 slot {slot} now matches the active profile ({source:02x?}); active profile unchanged");
    Ok(())
}

/// Recovery-only path for this test's completed, identity-bearing capture. It never writes
/// page 0, the active profile, ROM, or a profile other than the tested disabled page 2.
fn restore_spare_profile(
    mut device: Device<HidrawTransport>,
    directory: &Path,
) -> Result<(), Box<dyn Error>> {
    inspect_backup(directory)?;
    if fs::read(directory.join("write-started"))?
        != b"page 2 planned; restoration required if different from page-02.bin\n"
    {
        return Err(invalid("not a recognized spare-profile test backup").into());
    }
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.join("manifest.json"))?)?;
    let (mut index, desc) = matching_device(&mut device, &manifest)?;
    if desc.profile_count != 5 || desc.sector_count != 16 || desc.sector_size != SECTOR_SIZE as u16
    {
        return Err(invalid("unexpected recovery geometry").into());
    }
    if directory.join("test-result.json").exists() {
        compare_backup(&mut device, directory)?;
        let saved = fs::read(directory.join("page-00.bin"))?;
        confirm_spare_inactive(&mut device, index, &saved)?;
        println!("completed test backup already matches connected device; no write sent");
        return Ok(());
    }
    let pages = checked_bank(directory, &manifest["pages"], desc.sector_count, true)?;
    let entries = parse_directory(&pages[0], 0, desc.profile_count, desc.sector_count)?;
    if entries.len() < 2
        || entries[0].page != 1
        || !entries[0].enabled
        || entries[1].page != 2
        || entries[1].enabled
        || device.query(index, 2, &[])?.first() != Some(&1)
        || device.query(index, 4, &[])?.get(..2) != Some(&[0, 1][..])
    {
        return Err(invalid("unsafe profile mode, active page or directory for recovery").into());
    }
    let original = Profile::parse_format2(2, &pages[2])?;
    original.validate_crc()?;
    let proposed = fs::read(directory.join("planned-page-02.bin"))?;
    let mut expected = original.clone();
    if original.dpi(1)? != 800 {
        return Err(invalid("spare page layout changed").into());
    }
    expected.set_dpi(1, 850)?;
    expected.finalize_crc();
    if proposed != expected.as_bytes() {
        return Err(invalid("spare-profile test plan differs from expected delta").into());
    }
    // Refuse restoration if any other writable/ROM page has changed since the capture.
    for (page, saved) in pages.iter().enumerate() {
        if page != 2 && writable_page(&mut device, index, page as u8)? != *saved {
            return Err(invalid("other writable sector differs from recovery backup").into());
        }
    }
    let rom = checked_bank(
        directory,
        &manifest["rom_pages"],
        desc.rom_profile_count + 1,
        false,
    )?;
    compare_bank(&rom, 1, |kind, page, offset| {
        Ok(device.query_long(index, 5, &[kind, page, (offset >> 8) as u8, offset as u8])?)
    })?;
    let original_bytes = original.serialize();
    if writable_page(&mut device, index, 2)? != original_bytes {
        for _ in 0..2 {
            confirm_spare_inactive(&mut device, index, &pages[0])?;
            known_clients_stopped()?;
            let write = write_writable_sector(&mut device, index, 2, &original_bytes);
            drop(device);
            (device, index) = reconnect_matching(&manifest)?;
            if writable_page(&mut device, index, 2)? == original_bytes {
                if let Err(error) = write {
                    eprintln!("restore ACK lost but exact sector readback succeeded: {error}");
                }
                break;
            }
        }
    }
    compare_backup(&mut device, directory)?;
    confirm_spare_inactive(&mut device, index, &pages[0])?;
    println!("recovery verified: all writable and ROM sectors match backup; page 1 still active");
    Ok(())
}

fn owner_socket() -> std::path::PathBuf {
    let uid = unsafe { libc::getuid() };
    std::path::PathBuf::from(format!("/run/user/{uid}/g502d.sock"))
}

/// Cooperate with g502d so this CLI cannot open HID++ between daemon checks or startup.
fn lock_direct_access(lock: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(lock)?;
    if unsafe {
        libc::flock(
            std::os::fd::AsRawFd::as_raw_fd(&file),
            libc::LOCK_EX | libc::LOCK_NB,
        )
    } != 0
    {
        return Err(io::Error::other(
            "G502 HID++ is owned by g502d; use g502ctl owner",
        ));
    }
    Ok(file)
}

fn connect_owner(path: &Path) -> io::Result<UnixStream> {
    let deadline = Instant::now() + Duration::from_millis(750);
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return Ok(stream),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
}

fn owner_request(args: &[std::ffi::OsString]) -> Result<(), Box<dyn Error>> {
    let request = match args {
        [action] if action == "status" => json!({"cmd": "status"}),
        [action] if action == "led-status" => json!({"cmd": "led_status"}),
        [action] if action == "cycle-dpi" => json!({"cmd": "cycle_dpi"}),
        [action] if action == "cycle-profile" => json!({"cmd": "cycle_profile"}),
        [action, dpi] if action == "set-dpi" => {
            json!({"cmd": "set_dpi", "dpi": dpi.to_str().ok_or_else(|| invalid("invalid DPI"))?.parse::<u16>()?})
        }
        [action, rate] if action == "set-rate" => {
            json!({"cmd": "set_rate", "interval_ms": rate.to_str().ok_or_else(|| invalid("invalid interval"))?.parse::<u8>()?})
        }
        [action, color] if action == "set-rgb" => {
            let value = color.to_str().ok_or_else(|| invalid("invalid RGB"))?.strip_prefix('#')
                .ok_or_else(|| invalid("expected #RRGGBB"))?;
            if value.len() != 6 || !value.is_ascii() {
                return Err(invalid("expected #RRGGBB").into());
            }
            let rgb: Vec<_> = (0..3).map(|i| u8::from_str_radix(&value[2*i..2*i+2], 16)).collect::<Result<_, _>>()?;
            json!({"cmd": "set_rgb", "rgb": rgb})
        }
        _ => return Err(invalid("usage: g502ctl owner <status|led-status|cycle-dpi|cycle-profile|set-dpi DPI|set-rate MS|set-rgb #RRGGBB>").into()),
    };
    let mut stream = connect_owner(&owner_socket())?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    serde_json::to_writer(&mut stream, &request)?;
    stream.write_all(b"\n")?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let response: serde_json::Value = serde_json::from_str(&line)?;
    if response["ok"] != true {
        return Err(io::Error::other(
            response["error"]
                .as_str()
                .unwrap_or("G502 owner request failed"),
        )
        .into());
    }
    println!("{}", response["data"]);
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [command, tail @ ..] = args.as_slice() {
        if command == "owner" {
            return owner_request(tail);
        }
    }
    let command = match args.as_slice() {
        [command]
            if command == "probe"
                || command == "status"
                || command == "info"
                || command == "input-info"
                || command == "observe-f13"
                || command == "observe-buttons" =>
        {
            command
        }
        [command, _]
            if command == "backup"
                || command == "inspect-backup"
                || command == "show-backup"
                || command == "compare-backup" =>
        {
            command
        }
        [command, _, flag]
            if (command == "test-spare-profile"
                || command == "restore-spare-profile"
                || command == "enable-spare-profile"
                || command == "disable-spare-profile")
                && flag == "--authorized-write-restore" =>
        {
            command
        }
        [command, _, _, flag]
            if command == "copy-binding-to-spare" && flag == "--authorized-write-restore" =>
        {
            command
        }
        _ => {
            eprintln!("Usage: g502ctl <owner status|owner led-status|owner cycle-dpi|owner cycle-profile|owner set-dpi DPI|owner set-rate MS|owner set-rgb #RRGGBB|probe|status|info|input-info|observe-f13|observe-buttons|backup NEW_DIRECTORY|inspect-backup DIRECTORY|show-backup DIRECTORY|compare-backup DIRECTORY|test-spare-profile NEW_DIRECTORY --authorized-write-restore|restore-spare-profile TEST_DIRECTORY --authorized-write-restore|enable-spare-profile NEW_DIRECTORY --authorized-write-restore|disable-spare-profile NEW_DIRECTORY --authorized-write-restore|copy-binding-to-spare NEW_DIRECTORY SLOT --authorized-write-restore>");
            std::process::exit(2);
        }
    };
    if command == "input-info" {
        let pointer = find_pointer_device();
        let keyboard = find_keyboard_device();
        if let Ok((path, device)) = &pointer {
            println!(
                "G502 pointer endpoint: {} ({:?})",
                path.display(),
                device.name()
            );
        }
        if let Ok((path, device)) = &keyboard {
            println!(
                "G502 F13 keyboard endpoint: {} ({:?})",
                path.display(),
                device.name()
            );
        }
        if pointer.is_err() && keyboard.is_err() {
            return Err(
                io::Error::new(io::ErrorKind::NotFound, "G502 evdev endpoints not found").into(),
            );
        }
        return Ok(());
    }
    if command == "observe-f13" {
        let mut observer = PassiveInput::connect()?;
        println!("device: {}", observer.path().expect("connected").display());
        println!("F13: {:?}", observer.next_event()?);
        return Ok(());
    }
    if command == "observe-buttons" {
        match observe_buttons(std::time::Duration::from_secs(10))? {
            Some(ButtonObservation::Pointer { code, transition }) => {
                println!("pointer {code:?}: {transition:?}")
            }
            Some(ButtonObservation::KeyboardF13(transition)) => {
                println!("keyboard F13: {transition:?}")
            }
            None => println!("no G502 button/F13 transition within 10 seconds"),
        }
        return Ok(());
    }
    if command == "inspect-backup" {
        let (profiles, macros) = inspect_backup(Path::new(&args[1]))?;
        println!("backup verified: {profiles} enabled writable profiles, {macros} decoded macros; no restore validation");
        return Ok(());
    }
    if command == "show-backup" {
        return show_backup(Path::new(&args[1]));
    }
    let _exclusive_cli = lock_direct_access(&owner_socket().with_file_name("g502d.lock"))?;
    let path = find_device()?;
    let mut device = Device::new(HidrawTransport::open(&path)?);
    match command.to_str() {
        Some("probe") => {
            let (major, minor) = device.protocol_version()?;
            println!("device: {}", path.display());
            println!("HID++ protocol: {major}.{minor}");
            for (id, index) in device.features()? {
                println!("feature 0x{id:04x}: index 0x{index:02x}");
            }
        }
        Some("status") => {
            let onboard = feature(&mut device, 0x8100)?;
            let mode = device.query(onboard, 2, &[])?;
            let active = device.query(onboard, 4, &[])?;
            let dpi = feature(&mut device, 0x2201)?;
            let current = CurrentDpi::parse(&device.query(dpi, 2, &[0])?)?;
            let rate = feature(&mut device, 0x8060)?;
            let interval = device.query(rate, 1, &[])?;
            println!("device: {}", path.display());
            println!(
                "onboard mode: {}",
                mode.first()
                    .ok_or_else(|| invalid("missing onboard mode"))?
            );
            if active.len() < 2 {
                return Err(invalid("missing active profile").into());
            }
            println!("active memory type: {} page: {}", active[0], active[1]);
            println!("DPI: {} (default {})", current.current, current.default);
            println!(
                "report interval: {} ms",
                interval
                    .first()
                    .ok_or_else(|| invalid("missing report interval"))?
            );
        }
        Some("info") => {
            let (identity, firmware) = identity(&mut device)?;
            let onboard = feature(&mut device, 0x8100)?;
            let (_, desc) = description(&mut device, onboard)?;
            let buttons = feature(&mut device, 0x8110)?;
            let count = button_count(&device.query(buttons, 0, &[])?)?;
            let mapping = button_mapping(&device.query(buttons, 3, &[])?, count)?;
            let (zones, _) = led_zones(&mut device)?;
            let dpi = feature(&mut device, 0x2201)?;
            let supported = SupportedDpi::parse(&device.query(dpi, 1, &[0])?)?;
            let rate = feature(&mut device, 0x8060)?;
            let intervals = ReportRates::parse(&device.query(rate, 0, &[])?)?.intervals_ms();
            println!("device: {}", path.display());
            println!("identity: {identity:?}");
            for (index, entity) in firmware.iter().enumerate() {
                println!("firmware {index}: {entity}");
            }
            println!("onboard: {desc:?}");
            println!("buttons: {count}");
            println!("host-mode button mapping: {mapping:?}");
            println!("supported DPI: {supported:?}");
            println!("report intervals (ms): {intervals:?}");
            println!("LED zones: {zones}");
            for zone in 0..zones {
                let details = led_zone_details(&mut device, zone)?;
                println!(
                    "zone {zone} info: {:02x?}; effect: {:02x?}",
                    details.description, details.current
                );
                for (effect, descriptor) in details.effects.iter().enumerate() {
                    println!("zone {zone} effect {effect}: {descriptor:02x?}");
                }
            }
        }
        Some("backup") => backup(&mut device, Path::new(&args[1]))?,
        Some("test-spare-profile") => test_spare_profile(device, Path::new(&args[1]))?,
        Some("restore-spare-profile") => restore_spare_profile(device, Path::new(&args[1]))?,
        Some("enable-spare-profile") => enable_spare_profile(device, Path::new(&args[1]))?,
        Some("disable-spare-profile") => disable_spare_profile(device, Path::new(&args[1]))?,
        Some("copy-binding-to-spare") => {
            let slot: usize = args[2]
                .to_str()
                .ok_or_else(|| invalid("slot must be a number in 0..16"))?
                .parse()
                .map_err(|_| invalid("slot must be a number in 0..16"))?;
            copy_binding_to_spare(device, Path::new(&args[1]), slot)?
        }
        Some("compare-backup") => {
            compare_backup(&mut device, Path::new(&args[1]))?;
            println!("connected device matches backup identity, geometry and sectors; no restore validation");
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The directory image must only ever differ from the original by the enabled flag
    /// and its CRC. Vector: operator G502 HERO writable page 0 (CRC 0x1b6f), captured
    /// read-only 2026-12-16.
    #[test]
    fn enabling_a_directory_slot_changes_only_the_flag_and_crc() {
        // Bytes 0..24 verbatim from the captured sector; 24..253 are the erased tail.
        let mut original = [0xff_u8; SECTOR_SIZE];
        original[..24].copy_from_slice(&[
            0x00, 0x01, 0x01, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04,
            0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00,
        ]);
        let crc = crc_ccitt(&original[..SECTOR_SIZE - 2]);
        original[SECTOR_SIZE - 2..].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(crc, 0x1b6f, "vector must reproduce the captured directory CRC");
        assert!(sector_crc_valid(&original));

        let proposed = directory_with_slot_state(&original, 5, 16, 2, true).unwrap();
        assert!(sector_crc_valid(&proposed));
        let changed: Vec<usize> = (0..SECTOR_SIZE)
            .filter(|&i| original[i] != proposed[i])
            .collect();
        assert_eq!(changed, vec![6, SECTOR_SIZE - 2, SECTOR_SIZE - 1]);
        assert_eq!(proposed[6], 1);
        assert_eq!(
            u16::from_be_bytes([proposed[SECTOR_SIZE - 2], proposed[SECTOR_SIZE - 1]]),
            0xd96a
        );

        let entries = parse_directory(&proposed, 0, 5, 16).unwrap();
        assert!(entries[0].enabled && entries[0].page == 1);
        assert!(entries[1].enabled && entries[1].page == 2);
        assert!(!entries[2].enabled);

        // An already-enabled slot is refused rather than rewritten.
        assert!(directory_with_slot_state(&proposed, 5, 16, 2, true).is_err());
        assert!(directory_with_slot_state(&proposed, 5, 16, 0, true).is_err());
        assert!(directory_with_slot_state(&proposed, 5, 16, 6, true).is_err());
    }

    /// Disabling slot 2 must reproduce the pre-enable directory byte-for-byte, and a
    /// disabled or last-enabled slot must be refused.
    #[test]
    fn disabling_a_directory_slot_reverses_the_enable_exactly() {
        let mut original = [0xff_u8; SECTOR_SIZE];
        original[..24].copy_from_slice(&[
            0x00, 0x01, 0x01, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04,
            0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00,
        ]);
        let crc = crc_ccitt(&original[..SECTOR_SIZE - 2]);
        original[SECTOR_SIZE - 2..].copy_from_slice(&crc.to_be_bytes());
        assert_eq!(crc, 0x1b6f);

        let enabled = directory_with_slot_state(&original, 5, 16, 2, true).unwrap();
        let disabled = directory_with_slot_state(&enabled, 5, 16, 2, false).unwrap();
        assert_eq!(disabled, original);
        assert_eq!(
            u16::from_be_bytes([disabled[SECTOR_SIZE - 2], disabled[SECTOR_SIZE - 1]]),
            0x1b6f
        );

        let already_disabled = directory_with_slot_state(&original, 5, 16, 2, false).unwrap_err();
        assert!(already_disabled.to_string().contains("already disabled"));
        let last_enabled = directory_with_slot_state(&original, 5, 16, 1, false).unwrap_err();
        assert!(last_enabled.to_string().contains("last enabled"));
    }

    /// A directory whose CRC is wrong must never be turned into a write image, even
    /// though re-CRCing would produce a self-consistent sector.
    #[test]
    fn a_corrupt_directory_is_rejected_before_any_flag_change() {
        let mut original = [0xff_u8; SECTOR_SIZE];
        original[..24].copy_from_slice(&[
            0x00, 0x01, 0x01, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04,
            0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00,
        ]);
        original[SECTOR_SIZE - 2..].copy_from_slice(&[0xde, 0xad]);
        assert!(!sector_crc_valid(&original));
        let error = directory_with_slot_state(&original, 5, 16, 2, true).unwrap_err();
        assert!(
            error.to_string().contains("invalid CRC"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn owner_client_tolerates_socket_startup_race_without_hidraw_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("owner.sock");
        let late_socket = socket.clone();
        let server = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(75));
            let listener = std::os::unix::net::UnixListener::bind(late_socket).unwrap();
            listener.accept().unwrap();
        });
        connect_owner(&socket).unwrap();
        server.join().unwrap();
        assert_eq!(
            connect_owner(&dir.path().join("absent"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn direct_cli_cannot_open_while_owner_holds_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owner.lock");
        let owner = lock_direct_access(&path).unwrap();
        assert!(lock_direct_access(&path).is_err());
        drop(owner);
        assert!(lock_direct_access(&path).is_ok());
    }

    #[test]
    fn reads_final_overlapping_block_and_rejects_changes() {
        for size in [16, 32, 255, 512] {
            let expected: Vec<u8> = (0..size).map(|i| i as u8).collect();
            let mut offsets = Vec::new();
            let actual = read_page(
                |offset| {
                    let offset = usize::from(offset);
                    offsets.push(offset);
                    Ok(expected[offset..offset + 16].to_vec())
                },
                size,
            )
            .unwrap();
            assert_eq!(actual, expected);
            assert_eq!(*offsets.last().unwrap(), size - 16);
            assert_eq!(offsets.len(), size.div_ceil(16));
        }
        let error = read_page(|offset| Ok(vec![offset as u8; 16]), 17).unwrap_err();
        assert!(error.to_string().contains("changed during read"));
        assert!(read_page(|_| Ok(vec![0; 15]), 16).is_err());
    }

    #[test]
    fn rejects_sector_change_between_read_passes() {
        let mut calls = 0;
        let error = stable_page(
            |_| {
                calls += 1;
                Ok(vec![if calls == 1 { 1 } else { 2 }; 16])
            },
            16,
        )
        .unwrap_err();
        assert!(error.to_string().contains("between read passes"));
        assert_eq!(calls, 2);
    }

    #[test]
    fn rejects_unsupported_geometry_before_creating_directory() {
        let raw = [1, 2, 1, 5, 5, 11, 32, 2, 0, 10, 1];
        assert_eq!(
            geometry(OnboardDescription::parse(&raw).unwrap()).unwrap(),
            512
        );
        for (model, sectors, high, low) in [(2, 16, 0, 255), (1, 33, 0, 255), (1, 16, 2, 1)] {
            let mut raw = raw;
            raw[0] = model;
            raw[6] = sectors;
            raw[7] = high;
            raw[8] = low;
            assert!(geometry(OnboardDescription::parse(&raw).unwrap()).is_err());
        }
    }

    #[test]
    fn offline_inspection_verifies_pages_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let mut writable_dir = [0xff; SECTOR_SIZE];
        writable_dir[..6].copy_from_slice(&[0, 1, 1, 0, 0xff, 0xff]);
        let mut directory = Profile::parse_format2(2, &writable_dir).unwrap();
        directory.finalize_crc();
        let mut rom_dir = [0xff; SECTOR_SIZE];
        rom_dir[..6].copy_from_slice(&[1, 1, 1, 0, 0xff, 0xff]);
        let mut rom_directory = Profile::parse_format2(2, &rom_dir).unwrap();
        rom_directory.finalize_crc();
        let mut active = [0; SECTOR_SIZE];
        active[32..160].fill(0xff);
        let mut active = Profile::parse_format2(2, &active).unwrap();
        active.finalize_crc();
        let writable = [
            directory.serialize(),
            active.serialize(),
            [0xff; SECTOR_SIZE],
        ];
        let mut rom_metadata = rom_directory.serialize();
        rom_metadata[253..].copy_from_slice(&[0, 0]); // ROM tail is not a CRC.
        let rom = [rom_metadata, active.serialize()];
        let mut page_map = json!({});
        let mut rom_map = json!({});
        for (bank, sectors) in [(false, &writable[..]), (true, &rom[..])] {
            for (index, bytes) in sectors.iter().enumerate() {
                let name = if bank {
                    format!("rom-page-{index:02}.bin")
                } else {
                    format!("page-{index:02}.bin")
                };
                fs::write(dir.path().join(&name), bytes).unwrap();
                let hash = format!("{:x}", Sha256::digest(bytes));
                if bank {
                    rom_map[index.to_string()] = json!({"file": name, "sha256": hash});
                } else {
                    let erased = bytes.iter().all(|byte| *byte == 0xff);
                    page_map[index.to_string()] = json!({"file": name, "sha256": hash,
                        "erased": erased, "crc_valid": if erased { None } else { Some(true) }});
                }
            }
        }
        let mut manifest = json!({
            "device_id": "046d:c08b", "description_hex": "0102010101010300ff0a01",
            "sector_count": 3, "rom_profile_count": 1, "profile_count": 1,
            "button_count": 1, "sector_size": 255, "profile_format": 2, "macro_format": 1,
            "directory_integrity": {"writable_valid": true, "rom_valid": true},
            "pages": page_map, "rom_pages": rom_map,
        });
        let manifest_file = dir.path().join("manifest.json");
        fs::write(&manifest_file, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert_eq!(inspect_backup(dir.path()).unwrap(), (1, 0));
        let profile_file = dir.path().join("page-01.bin");
        let mut changed = active.serialize();
        changed[0] ^= 1;
        fs::write(&profile_file, changed).unwrap();
        assert!(inspect_backup(dir.path())
            .unwrap_err()
            .to_string()
            .contains("SHA-256"));
        fs::write(profile_file, active.serialize()).unwrap();
        manifest["directory_integrity"]["rom_valid"] = json!(false);
        fs::write(manifest_file, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(inspect_backup(dir.path())
            .unwrap_err()
            .to_string()
            .contains("directory integrity"));
    }

    #[test]
    fn compare_bank_double_reads_and_rejects_live_mismatch_or_instability() {
        let original: Vec<u8> = (0..SECTOR_SIZE).map(|index| index as u8).collect();
        let expected = vec![original.clone(), vec![0x5a; SECTOR_SIZE]];
        let mut calls = Vec::new();
        compare_bank(&expected, 1, |kind, page, offset| {
            calls.push((kind, page, offset));
            let start = usize::from(offset);
            Ok(expected[usize::from(page)][start..start + 16].to_vec())
        })
        .unwrap();
        assert_eq!(calls.len(), 2 * 2 * SECTOR_SIZE.div_ceil(16));
        assert!(calls.iter().all(|(kind, _, _)| *kind == 1));

        let error = compare_bank(&expected, 0, |_, _, _| Ok(vec![0x11; 16])).unwrap_err();
        assert!(error.to_string().contains("differs from backed-up sector"));

        let mut reads = 0;
        let error = compare_bank(&expected[..1], 0, |_, _, offset| {
            if offset == 0 {
                reads += 1;
            }
            let start = usize::from(offset);
            let mut bytes = original[start..start + 16].to_vec();
            if reads == 2 {
                bytes.fill(0x7f);
            }
            Ok(bytes)
        })
        .unwrap_err();
        assert!(error.to_string().contains("between read passes"));
    }

    #[test]
    fn service_preflight_fails_closed_on_active_unknown_or_failed_state() {
        use std::os::unix::process::ExitStatusExt;
        let mut output = std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: b"inactive\n".to_vec(),
            stderr: Vec::new(),
        };
        assert!(service_inactive(&output));
        output.stdout = b"active\n".to_vec();
        assert!(!service_inactive(&output));
        output.stdout = b"failed\n".to_vec();
        assert!(!service_inactive(&output));
        output.stdout = b"inactive\n".to_vec();
        output.status = std::process::ExitStatus::from_raw(1 << 8);
        assert!(!service_inactive(&output));
    }

    #[test]
    fn profile_view_preserves_opaque_bindings_and_reports_stages() {
        let mut profile = Profile::parse_format2(2, &[0; SECTOR_SIZE]).unwrap();
        profile.set_name("Offline").unwrap();
        profile.set_dpi(0, 1600).unwrap();
        profile
            .set_binding(BindingLayer::Normal, 0, [1, 2, 3, 4])
            .unwrap();
        profile.finalize_crc();
        let lines = profile_lines(&profile, 1, true, 2).unwrap();
        assert!(lines[0].contains("page 1 enabled=true name=\"Offline\""));
        assert!(lines[0].contains("DPI=[1600, 0, 0, 0, 0]"));
        assert!(lines
            .iter()
            .any(|line| line.contains("Normal binding slot 1: [01, 02, 03, 04]")));
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("binding slot "))
                .count(),
            4
        );
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains("LED zone"))
                .count(),
            2
        );
    }

    #[test]
    fn inactive_spare_guard_rejects_active_page_and_directory_drift() {
        use std::time::Duration;
        struct Fake {
            last: Vec<u8>,
            active: u8,
            changed_dir: bool,
        }
        impl ReportTransport for Fake {
            fn send(&mut self, request: &[u8]) -> io::Result<()> {
                self.last = request.to_vec();
                Ok(())
            }
            fn receive(&mut self, _: Duration) -> io::Result<Option<Vec<u8>>> {
                let mut reply = vec![0u8; self.last.len()];
                reply[..4].copy_from_slice(&self.last[..4]);
                match self.last[3] >> 4 {
                    5 => {
                        let offset = u16::from_be_bytes([self.last[6], self.last[7]]) as usize;
                        reply[4..20].copy_from_slice(&[0x55; SECTOR_SIZE][offset..offset + 16]);
                        if self.changed_dir {
                            reply[4] = 0x11;
                        }
                    }
                    2 => reply[4] = 1,
                    4 => reply[4..6].copy_from_slice(&[0, self.active]),
                    _ => panic!("unexpected query"),
                }
                Ok(Some(reply))
            }
        }
        for (active, changed_dir, passes) in [(1, false, true), (2, false, false), (1, true, false)]
        {
            let mut device = Device::new(Fake {
                last: Vec::new(),
                active,
                changed_dir,
            });
            assert_eq!(
                confirm_spare_inactive(&mut device, 0x0c, &[0x55; SECTOR_SIZE]).is_ok(),
                passes
            );
        }
    }

    #[test]
    fn sector_write_uses_address_blocks_end_and_pads_last_block() {
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::time::Duration;
        struct Recording {
            requests: Rc<RefCell<Vec<Vec<u8>>>>,
            fail_at: Option<usize>,
        }
        impl ReportTransport for Recording {
            fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
                self.requests.borrow_mut().push(bytes.to_vec());
                Ok(())
            }
            fn receive(&mut self, _: Duration) -> io::Result<Option<Vec<u8>>> {
                let requests = self.requests.borrow();
                if self.fail_at == Some(requests.len()) {
                    return Ok(None);
                }
                let last = requests.last().unwrap();
                let mut reply = vec![0; last.len()];
                reply[..4].copy_from_slice(&last[..4]);
                Ok(Some(reply))
            }
        }
        let requests = Rc::new(RefCell::new(Vec::new()));
        let mut device = Device::new(Recording {
            requests: requests.clone(),
            fail_at: None,
        });
        let mut original = Profile::parse_format2(2, &[0; SECTOR_SIZE]).unwrap();
        original.set_dpi(0, 800).unwrap();
        original.finalize_crc();
        let bytes = original.serialize();
        assert!(write_writable_sector(&mut device, 0x0c, 0, &bytes).is_err());
        assert!(requests.borrow().is_empty());
        write_writable_sector(&mut device, 0x0c, 2, &bytes).unwrap();
        let requests = requests.borrow();
        assert_eq!(requests.len(), 18);
        assert_eq!(&requests[0][4..10], &[0, 2, 0, 0, 0, 255]);
        assert_eq!(requests[0][3] >> 4, 6);
        assert!(requests[1..17].iter().all(|report| report[3] >> 4 == 7));
        assert_eq!(&requests[1][4..20], &bytes[..16]);
        assert_eq!(&requests[16][4..19], &bytes[240..]);
        assert_eq!(requests[16][19], 0);
        assert_eq!(requests[17][3] >> 4, 8);
        drop(requests);
        let failed = Rc::new(RefCell::new(Vec::new()));
        let mut device = Device::new(Recording {
            requests: failed.clone(),
            fail_at: Some(3),
        });
        assert!(write_writable_sector(&mut device, 0x0c, 2, &bytes).is_err());
        assert_eq!(failed.borrow().len(), 3);
        assert_eq!(failed.borrow().last().unwrap()[3] >> 4, 7);
    }

    #[test]
    fn destination_must_not_exist() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("backup");
        new_directory(&target).unwrap();
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            new_directory(&target).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let file = root.path().join("file");
        write_file(&file, b"original").unwrap();
        assert_eq!(
            write_file(&file, b"replacement").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(file).unwrap(), b"original");
    }
}
