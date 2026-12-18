//! Lossless codec for one 255-byte Onboard Profiles format-2 profile sector.
//! The caller must confirm format 2 from the device description before parsing.

use super::features::{ReportRates, SupportedDpi};

pub const SECTOR_SIZE: usize = 255;
const DPI_COUNT: usize = 5;
const BINDING_COUNT: usize = 16;
const NAME_UNITS: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileError {
    UnsupportedFormat(u8),
    InvalidLength(usize),
    InvalidDpiIndex(u8),
    InvalidSlot(usize),
    InvalidCrc { stored: u16, computed: u16 },
    InvalidDirectory(&'static str),
    InvalidSettings(&'static str),
    UnexpectedDelta(usize),
    NameTooLong,
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedFormat(format) => {
                write!(f, "unsupported onboard profile format {format}")
            }
            Self::InvalidLength(len) => {
                write!(f, "profile sector has {len} bytes, expected {SECTOR_SIZE}")
            }
            Self::InvalidDpiIndex(index) => {
                write!(f, "invalid DPI index {index}, expected 0..{DPI_COUNT}")
            }
            Self::InvalidSlot(slot) => write!(f, "invalid profile slot {slot}"),
            Self::InvalidCrc { stored, computed } => {
                write!(f, "profile CRC {stored:04x} does not match {computed:04x}")
            }
            Self::InvalidDirectory(reason) => {
                write!(f, "invalid onboard profile directory: {reason}")
            }
            Self::InvalidSettings(reason) => write!(f, "invalid profile settings: {reason}"),
            Self::UnexpectedDelta(offset) => {
                write!(f, "unexpected profile change at byte {offset}")
            }
            Self::NameTooLong => write!(f, "profile name exceeds {NAME_UNITS} UTF-16 code units"),
        }
    }
}

impl std::error::Error for ProfileError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingLayer {
    Normal,
    Alternate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub memory_type: u8,
    pub page: u8,
    pub enabled: bool,
    pub unknown: u8,
}

/// Parse the fixed-size format-2 directory sector without discarding its original bytes.
/// The caller supplies the advertised number of profiles and sectors for this bank.
pub fn parse_directory(
    bytes: &[u8],
    memory_type: u8,
    profile_count: u8,
    sector_count: u8,
) -> Result<Vec<DirectoryEntry>, ProfileError> {
    if bytes.len() != SECTOR_SIZE {
        return Err(ProfileError::InvalidLength(bytes.len()));
    }
    if profile_count == 0
        || usize::from(profile_count) * 4 + 2 > SECTOR_SIZE
        || sector_count <= profile_count
        || memory_type > 1
    {
        return Err(ProfileError::InvalidDirectory("unsupported geometry"));
    }
    let mut entries = Vec::with_capacity(usize::from(profile_count));
    for slot in 0..usize::from(profile_count) {
        let offset = slot * 4;
        let page = bytes[offset + 1];
        if bytes[offset] != memory_type || page == 0 || page >= sector_count {
            return Err(ProfileError::InvalidDirectory("profile address"));
        }
        if bytes[offset + 2] > 1 {
            return Err(ProfileError::InvalidDirectory("enabled flag"));
        }
        if entries
            .iter()
            .any(|entry: &DirectoryEntry| entry.page == page)
        {
            return Err(ProfileError::InvalidDirectory("duplicate page"));
        }
        entries.push(DirectoryEntry {
            memory_type,
            page,
            enabled: bytes[offset + 2] != 0,
            unknown: bytes[offset + 3],
        });
    }
    let terminator = usize::from(profile_count) * 4;
    if bytes[terminator..terminator + 2] != [0xff, 0xff] {
        return Err(ProfileError::InvalidDirectory("missing terminator"));
    }
    Ok(entries)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    sector: [u8; SECTOR_SIZE],
}

impl Profile {
    pub fn parse_format2(format: u8, bytes: &[u8]) -> Result<Self, ProfileError> {
        if format != 2 {
            return Err(ProfileError::UnsupportedFormat(format));
        }
        let sector: [u8; SECTOR_SIZE] = bytes
            .try_into()
            .map_err(|_| ProfileError::InvalidLength(bytes.len()))?;
        for &index in &sector[1..=2] {
            Self::check_dpi_index(index)?;
        }
        Ok(Self { sector })
    }

    pub fn as_bytes(&self) -> &[u8; SECTOR_SIZE] {
        &self.sector
    }

    pub fn serialize(&self) -> [u8; SECTOR_SIZE] {
        self.sector
    }

    /// Check the big-endian CRC at the end of a confirmed format-2 sector.
    pub fn validate_crc(&self) -> Result<(), ProfileError> {
        let stored = u16::from_be_bytes(
            self.sector[SECTOR_SIZE - 2..]
                .try_into()
                .expect("CRC width"),
        );
        let computed = crc_ccitt(&self.sector[..SECTOR_SIZE - 2]);
        if stored != computed {
            return Err(ProfileError::InvalidCrc { stored, computed });
        }
        Ok(())
    }

    /// Explicitly update only the two checksum bytes after editing.
    pub fn finalize_crc(&mut self) {
        finalize_sector_crc(&mut self.sector);
    }

    /// CRC-valid output only; callers must separately validate device settings and recovery.
    pub fn ready_to_write(&self) -> Result<[u8; SECTOR_SIZE], ProfileError> {
        self.validate_crc()?;
        Ok(self.sector)
    }

    /// Offline gate for a DPI/report-rate-only edit of a previously captured format-2 sector.
    /// This does not validate identity, ownership, live sector equality or a restoration path.
    pub fn validate_settings_delta(
        &self,
        original: &Self,
        supported_dpi: &SupportedDpi,
        report_rates: ReportRates,
    ) -> Result<(), ProfileError> {
        original.validate_crc()?;
        self.validate_crc()?;
        if let Some(offset) =
            (13..SECTOR_SIZE - 2).find(|&offset| self.sector[offset] != original.sector[offset])
        {
            return Err(ProfileError::UnexpectedDelta(offset));
        }
        if self.sector[..13] == original.sector[..13] {
            return Err(ProfileError::InvalidSettings("no settings changed"));
        }
        if !report_rates.supports(self.report_interval_ms()) {
            return Err(ProfileError::InvalidSettings("unsupported report interval"));
        }
        for slot in 0..DPI_COUNT {
            let dpi = self.dpi(slot)?;
            // Empty slots are represented by zero, not an advertised sensor setting.
            if dpi != 0 && !supported_dpi.supports(dpi) {
                return Err(ProfileError::InvalidSettings("unsupported DPI"));
            }
        }
        if self.dpi(usize::from(self.default_dpi_index()))? == 0
            || self.dpi(usize::from(self.shifted_dpi_index()))? == 0
        {
            return Err(ProfileError::InvalidSettings("selected DPI slot is empty"));
        }
        Ok(())
    }

    pub fn report_interval_ms(&self) -> u8 {
        self.sector[0]
    }

    pub fn set_report_interval_ms(&mut self, interval: u8) {
        self.sector[0] = interval;
    }

    pub fn default_dpi_index(&self) -> u8 {
        self.sector[1]
    }

    pub fn shifted_dpi_index(&self) -> u8 {
        self.sector[2]
    }

    pub fn set_default_dpi_index(&mut self, index: u8) -> Result<(), ProfileError> {
        Self::check_dpi_index(index)?;
        self.sector[1] = index;
        Ok(())
    }

    pub fn set_shifted_dpi_index(&mut self, index: u8) -> Result<(), ProfileError> {
        Self::check_dpi_index(index)?;
        self.sector[2] = index;
        Ok(())
    }

    pub fn dpi(&self, index: usize) -> Result<u16, ProfileError> {
        let offset = Self::dpi_offset(index)?;
        Ok(u16::from_le_bytes([
            self.sector[offset],
            self.sector[offset + 1],
        ]))
    }

    pub fn set_dpi(&mut self, index: usize, value: u16) -> Result<(), ProfileError> {
        let offset = Self::dpi_offset(index)?;
        self.sector[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    /// Binding bytes are opaque; decoding their meanings requires separate validation.
    pub fn binding(&self, layer: BindingLayer, slot: usize) -> Result<[u8; 4], ProfileError> {
        let offset = Self::binding_offset(layer, slot)?;
        Ok(self.sector[offset..offset + 4]
            .try_into()
            .expect("fixed binding width"))
    }

    pub fn set_binding(
        &mut self,
        layer: BindingLayer,
        slot: usize,
        bytes: [u8; 4],
    ) -> Result<(), ProfileError> {
        let offset = Self::binding_offset(layer, slot)?;
        self.sector[offset..offset + 4].copy_from_slice(&bytes);
        Ok(())
    }

    /// Return all code units, including padding and malformed UTF-16, without normalizing them.
    pub fn name_units(&self) -> [u16; NAME_UNITS] {
        std::array::from_fn(|index| {
            let offset = 160 + 2 * index;
            u16::from_le_bytes([self.sector[offset], self.sector[offset + 1]])
        })
    }

    pub fn name(&self) -> Result<String, std::string::FromUtf16Error> {
        let units = self.name_units();
        let end = units
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(NAME_UNITS);
        String::from_utf16(&units[..end])
    }

    pub fn set_name_units(&mut self, units: [u16; NAME_UNITS]) {
        for (index, unit) in units.iter().enumerate() {
            let offset = 160 + 2 * index;
            self.sector[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
        }
    }

    pub fn set_name(&mut self, name: &str) -> Result<(), ProfileError> {
        let units: Vec<_> = name.encode_utf16().collect();
        if units.len() > NAME_UNITS {
            return Err(ProfileError::NameTooLong);
        }
        let mut padded = [0; NAME_UNITS];
        padded[..units.len()].copy_from_slice(&units);
        self.set_name_units(padded);
        Ok(())
    }

    /// The two 11-byte LED records are opaque; no effect semantics are assumed.
    pub fn led_effect(&self, index: usize) -> Result<[u8; 11], ProfileError> {
        let offset = Self::led_offset(index)?;
        Ok(self.sector[offset..offset + 11]
            .try_into()
            .expect("fixed effect width"))
    }

    pub fn set_led_effect(&mut self, index: usize, bytes: [u8; 11]) -> Result<(), ProfileError> {
        let offset = Self::led_offset(index)?;
        self.sector[offset..offset + 11].copy_from_slice(&bytes);
        Ok(())
    }

    fn check_dpi_index(index: u8) -> Result<(), ProfileError> {
        if usize::from(index) >= DPI_COUNT {
            return Err(ProfileError::InvalidDpiIndex(index));
        }
        Ok(())
    }

    fn dpi_offset(index: usize) -> Result<usize, ProfileError> {
        if index >= DPI_COUNT {
            return Err(ProfileError::InvalidSlot(index));
        }
        Ok(3 + index * 2)
    }

    fn binding_offset(layer: BindingLayer, slot: usize) -> Result<usize, ProfileError> {
        if slot >= BINDING_COUNT {
            return Err(ProfileError::InvalidSlot(slot));
        }
        Ok(match layer {
            BindingLayer::Normal => 32,
            BindingLayer::Alternate => 96,
        } + slot * 4)
    }

    fn led_offset(index: usize) -> Result<usize, ProfileError> {
        if index >= 2 {
            return Err(ProfileError::InvalidSlot(index));
        }
        Ok(208 + index * 11)
    }
}

/// Finalize a raw 255-byte sector (including a macro sector) without interpreting its payload.
pub(crate) fn finalize_sector_crc(bytes: &mut [u8; SECTOR_SIZE]) {
    let crc = crc_ccitt(&bytes[..SECTOR_SIZE - 2]);
    bytes[SECTOR_SIZE - 2..].copy_from_slice(&crc.to_be_bytes());
}

/// Check a raw writable sector, including directory/unused sectors without parsing a profile.
/// An all-0xff erased sector has no valid stored checksum.
pub fn sector_crc_valid(bytes: &[u8]) -> bool {
    bytes.len() >= 2
        && crc_ccitt(&bytes[..bytes.len() - 2])
            == u16::from_be_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]])
}

// Logitech HID++ CRC-CCITT: seed 0xffff, polynomial 0x1021, no final XOR.
// Reference: libratbag src/hidpp-generic.c hidpp_crc_ccitt.
pub fn crc_ccitt(bytes: &[u8]) -> u16 {
    let mut crc = 0xffff_u16;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x8000 != 0 { 0x1021 } else { 0 };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8; SECTOR_SIZE] = &{
        let mut bytes = [0; SECTOR_SIZE];
        bytes[0] = 1;
        bytes[1] = 1;
        bytes[3] = 0xb0;
        bytes[4] = 0x04;
        bytes[32] = 0x80;
        bytes[33] = 1;
        bytes[35] = 1;
        bytes
    };

    #[test]
    fn format2_sector_round_trips_without_modification() {
        let profile = Profile::parse_format2(2, FIXTURE).unwrap();
        assert_eq!(profile.serialize(), *FIXTURE);
        assert_eq!(profile.report_interval_ms(), 1);
        assert_eq!(profile.default_dpi_index(), 1);
        assert_eq!(profile.shifted_dpi_index(), 0);
        assert_eq!(profile.dpi(0).unwrap(), 1200);
        assert_eq!(profile.dpi(4).unwrap(), 0);
        assert_eq!(
            profile.binding(BindingLayer::Normal, 0).unwrap(),
            [0x80, 1, 0, 1]
        );
    }

    #[test]
    fn rejects_wrong_format_length_and_indexes() {
        assert_eq!(
            Profile::parse_format2(1, FIXTURE),
            Err(ProfileError::UnsupportedFormat(1))
        );
        assert_eq!(
            Profile::parse_format2(2, &FIXTURE[..254]),
            Err(ProfileError::InvalidLength(254))
        );
        assert_eq!(
            Profile::parse_format2(2, &[0; 256]),
            Err(ProfileError::InvalidLength(256))
        );
        let mut bytes = *FIXTURE;
        bytes[1] = 5;
        assert_eq!(
            Profile::parse_format2(2, &bytes),
            Err(ProfileError::InvalidDpiIndex(5))
        );
        bytes[1] = 0;
        bytes[2] = 255;
        assert_eq!(
            Profile::parse_format2(2, &bytes),
            Err(ProfileError::InvalidDpiIndex(255))
        );
    }

    #[test]
    fn edits_only_the_requested_fields() {
        let mut profile = Profile::parse_format2(2, FIXTURE).unwrap();
        profile.set_report_interval_ms(8);
        profile.set_default_dpi_index(4).unwrap();
        profile.set_shifted_dpi_index(3).unwrap();
        profile.set_dpi(2, 0x1234).unwrap();
        profile
            .set_binding(BindingLayer::Normal, 15, [1, 2, 3, 4])
            .unwrap();
        profile
            .set_binding(BindingLayer::Alternate, 0, [5, 6, 7, 8])
            .unwrap();
        profile.set_name("G502 🖱").unwrap();
        profile.set_led_effect(1, [9; 11]).unwrap();
        let edited = profile.serialize();
        assert_eq!(&edited[0..3], &[8, 4, 3]);
        assert_eq!(&edited[7..9], &[0x34, 0x12]);
        assert_eq!(&edited[92..96], &[1, 2, 3, 4]);
        assert_eq!(&edited[96..100], &[5, 6, 7, 8]);
        assert_eq!(profile.name().unwrap(), "G502 🖱");
        assert_eq!(&edited[219..230], &[9; 11]);
        for index in 0..SECTOR_SIZE {
            let edited_field = (0..3).contains(&index)
                || (7..9).contains(&index)
                || (92..100).contains(&index)
                || (160..208).contains(&index)
                || (219..230).contains(&index);
            if !edited_field {
                assert_eq!(edited[index], FIXTURE[index], "byte {index}");
            }
        }
        assert_eq!(
            Profile::parse_format2(2, &edited).unwrap().serialize(),
            edited
        );
    }

    fn current_page(page: usize) -> Option<Vec<u8>> {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| std::path::PathBuf::from(home).join(".local/state"))
            })?;
        std::fs::read(state.join(format!(
            "hax/artifacts/g502-driver-2026-12-16/onboard/page-{page:02}.bin"
        )))
        .ok()
    }

    #[test]
    fn crc_ccitt_known_vector() {
        assert_eq!(crc_ccitt(b"123456789"), 0x29b1);
        let mut sector = b"123456789".to_vec();
        sector.extend_from_slice(&0x29b1_u16.to_be_bytes());
        assert!(sector_crc_valid(&sector));
        sector[0] ^= 1;
        assert!(!sector_crc_valid(&sector));
        assert!(!sector_crc_valid(&[0xff; SECTOR_SIZE]));
    }

    #[test]
    fn directory_references_and_terminator_are_checked() {
        let mut sector = [0xff; SECTOR_SIZE];
        sector[..10].copy_from_slice(&[0, 1, 1, 7, 0, 2, 0, 9, 0xff, 0xff]);
        let entries = parse_directory(&sector, 0, 2, 16).unwrap();
        assert_eq!(entries[0].page, 1);
        assert!(entries[0].enabled);
        assert_eq!(entries[0].unknown, 7);
        assert!(!entries[1].enabled);
        assert_eq!(
            parse_directory(&sector, 1, 2, 6),
            Err(ProfileError::InvalidDirectory("profile address"))
        );
        sector[5] = 1;
        assert_eq!(
            parse_directory(&sector, 0, 2, 16),
            Err(ProfileError::InvalidDirectory("duplicate page"))
        );
        sector[5] = 2;
        sector[6] = 2;
        assert_eq!(
            parse_directory(&sector, 0, 2, 16),
            Err(ProfileError::InvalidDirectory("enabled flag"))
        );
        sector[6] = 0;
        sector[8] = 0;
        assert_eq!(
            parse_directory(&sector, 0, 2, 16),
            Err(ProfileError::InvalidDirectory("missing terminator"))
        );
    }

    #[test]
    fn current_onboard_pages_validate_only_populated_profiles() {
        if let Some(bytes) = current_page(0) {
            let entries = parse_directory(&bytes, 0, 5, 16).unwrap();
            assert_eq!(
                entries.iter().map(|entry| entry.page).collect::<Vec<_>>(),
                [1, 2, 3, 4, 5]
            );
            assert_eq!(
                entries
                    .iter()
                    .map(|entry| entry.enabled)
                    .collect::<Vec<_>>(),
                [true, false, false, false, false]
            );
        }
        let expected = [0x69ba, 0xee5f, 0x372e, 0x9ba0, 0x9ba0];
        if current_page(1).is_none() {
            return;
        } // Optional private device snapshot.
        for page in 1..=15 {
            let bytes = current_page(page).expect("complete private snapshot");
            assert_eq!(bytes.len(), SECTOR_SIZE);
            if page <= 5 {
                assert!(sector_crc_valid(&bytes), "page {page}");
                assert_eq!(crc_ccitt(&bytes[..253]), expected[page - 1], "page {page}");
                assert_eq!(
                    u16::from_be_bytes(bytes[253..255].try_into().unwrap()),
                    expected[page - 1]
                );
                if page <= 3 {
                    let profile = Profile::parse_format2(2, &bytes).unwrap();
                    assert_eq!(profile.validate_crc(), Ok(()), "page {page}");
                    assert_eq!(
                        profile.ready_to_write().unwrap().as_slice(),
                        bytes,
                        "page {page}"
                    );
                } else {
                    assert_eq!(
                        Profile::parse_format2(2, &bytes),
                        Err(ProfileError::InvalidDpiIndex(255))
                    );
                }
            } else {
                assert!(bytes.iter().all(|&byte| byte == 0xff), "page {page}");
                assert!(!sector_crc_valid(&bytes));
                assert_eq!(crc_ccitt(&bytes[..253]), 0xb92a);
                assert_ne!(&bytes[253..], &0xb92a_u16.to_be_bytes());
                assert_eq!(
                    Profile::parse_format2(2, &bytes),
                    Err(ProfileError::InvalidDpiIndex(255))
                );
            }
        }
    }

    #[test]
    fn checksum_changes_only_on_explicit_finalize() {
        let mut raw = *FIXTURE;
        let checksum = crc_ccitt(&raw[..253]);
        raw[253..].copy_from_slice(&checksum.to_be_bytes());
        let mut profile = Profile::parse_format2(2, &raw).unwrap();
        profile.validate_crc().unwrap();
        let original = profile.serialize();
        profile.set_dpi(0, 2400).unwrap();
        let edited = profile.serialize();
        assert_eq!(&edited[SECTOR_SIZE - 2..], &original[SECTOR_SIZE - 2..]);
        assert_eq!(
            profile.ready_to_write(),
            Err(ProfileError::InvalidCrc {
                stored: u16::from_be_bytes(original[253..].try_into().unwrap()),
                computed: crc_ccitt(&edited[..253]),
            })
        );
        profile.finalize_crc();
        let finalized = profile.ready_to_write().unwrap();
        assert_eq!(&finalized[..253], &edited[..253]);
        assert_eq!(&finalized[253..], &crc_ccitt(&edited[..253]).to_be_bytes());
        let mut tampered = finalized;
        tampered[32] ^= 1;
        let invalid = Profile::parse_format2(2, &tampered).unwrap();
        assert!(matches!(
            invalid.ready_to_write(),
            Err(ProfileError::InvalidCrc { .. })
        ));
        assert_eq!(invalid.serialize(), tampered);
    }

    #[test]
    fn offline_settings_gate_preserves_opaque_bytes_and_checks_capabilities() {
        let mut original = Profile::parse_format2(2, FIXTURE).unwrap();
        original.finalize_crc();
        let dpi = SupportedDpi::parse(&[0, 0, 100, 0xe0, 50, 100, 0]).unwrap();
        let rates = ReportRates::parse(&[0x8b]).unwrap();
        let mut proposed = original.clone();
        proposed.set_dpi(1, 1600).unwrap();
        proposed.set_report_interval_ms(2);
        proposed.finalize_crc();
        proposed
            .validate_settings_delta(&original, &dpi, rates)
            .unwrap();
        assert_eq!(
            original.validate_settings_delta(&original, &dpi, rates),
            Err(ProfileError::InvalidSettings("no settings changed"))
        );
        let mut bad = proposed.clone();
        bad.set_dpi(1, 1625).unwrap();
        bad.finalize_crc();
        assert_eq!(
            bad.validate_settings_delta(&original, &dpi, rates),
            Err(ProfileError::InvalidSettings("unsupported DPI"))
        );
        bad = proposed.clone();
        bad.set_report_interval_ms(3);
        bad.finalize_crc();
        assert_eq!(
            bad.validate_settings_delta(&original, &dpi, rates),
            Err(ProfileError::InvalidSettings("unsupported report interval"))
        );
        bad = proposed.clone();
        bad.set_shifted_dpi_index(4).unwrap();
        bad.finalize_crc();
        assert_eq!(
            bad.validate_settings_delta(&original, &dpi, rates),
            Err(ProfileError::InvalidSettings("selected DPI slot is empty"))
        );
        bad = proposed.clone();
        bad.set_binding(BindingLayer::Normal, 0, [1, 2, 3, 4])
            .unwrap();
        bad.finalize_crc();
        assert_eq!(
            bad.validate_settings_delta(&original, &dpi, rates),
            Err(ProfileError::UnexpectedDelta(32))
        );
        bad = proposed.clone();
        bad.set_dpi(1, 2400).unwrap();
        assert!(matches!(
            bad.validate_settings_delta(&original, &dpi, rates),
            Err(ProfileError::InvalidCrc { .. })
        ));
        let mut bad_original = original.clone();
        bad_original.set_dpi(0, 2000).unwrap();
        assert!(matches!(
            proposed.validate_settings_delta(&bad_original, &dpi, rates),
            Err(ProfileError::InvalidCrc { .. })
        ));
    }

    #[test]
    fn invalid_edits_do_not_mutate_and_raw_name_units_round_trip() {
        let mut profile = Profile::parse_format2(2, FIXTURE).unwrap();
        assert_eq!(
            profile.set_default_dpi_index(5),
            Err(ProfileError::InvalidDpiIndex(5))
        );
        assert_eq!(
            profile.set_shifted_dpi_index(255),
            Err(ProfileError::InvalidDpiIndex(255))
        );
        assert_eq!(profile.set_dpi(5, 800), Err(ProfileError::InvalidSlot(5)));
        assert_eq!(
            profile.binding(BindingLayer::Normal, 16),
            Err(ProfileError::InvalidSlot(16))
        );
        assert_eq!(
            profile.set_binding(BindingLayer::Alternate, 16, [0; 4]),
            Err(ProfileError::InvalidSlot(16))
        );
        assert_eq!(profile.led_effect(2), Err(ProfileError::InvalidSlot(2)));
        assert_eq!(
            profile.set_led_effect(2, [0; 11]),
            Err(ProfileError::InvalidSlot(2))
        );
        assert_eq!(
            profile.set_name(&"a".repeat(25)),
            Err(ProfileError::NameTooLong)
        );
        assert_eq!(profile.serialize(), *FIXTURE);
        let mut units = profile.name_units();
        units[0] = 0xd800;
        units[1] = 0;
        profile.set_name_units(units);
        assert!(profile.name().is_err());
        assert_eq!(
            Profile::parse_format2(2, profile.as_bytes())
                .unwrap()
                .name_units(),
            units
        );
    }
}
