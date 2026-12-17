//! Validated decoders for the G502 HERO HID++ feature payloads.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Short { expected: usize, actual: usize },
    Invalid(&'static str),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short { expected, actual } => {
                write!(f, "HID++ response needs {expected} bytes, got {actual}")
            }
            Self::Invalid(reason) => write!(f, "invalid G502 capability: {reason}"),
        }
    }
}

impl std::error::Error for DecodeError {}

fn require(data: &[u8], count: usize) -> Result<(), DecodeError> {
    if data.len() < count {
        Err(DecodeError::Short {
            expected: count,
            actual: data.len(),
        })
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardDescription {
    pub memory_model: u8,
    pub profile_format: u8,
    pub macro_format: u8,
    pub profile_count: u8,
    pub rom_profile_count: u8,
    pub button_count: u8,
    pub sector_count: u8,
    pub sector_size: u16,
    pub mechanical_layout: u8,
    pub device_info: u8,
}

impl OnboardDescription {
    pub fn parse(data: &[u8]) -> Result<Self, DecodeError> {
        require(data, 11)?;
        let description = Self {
            memory_model: data[0],
            profile_format: data[1],
            macro_format: data[2],
            profile_count: data[3],
            rom_profile_count: data[4],
            button_count: data[5],
            sector_count: data[6],
            sector_size: u16::from_be_bytes([data[7], data[8]]),
            mechanical_layout: data[9],
            device_info: data[10],
        };
        if description.sector_count == 0 || description.sector_size < 16 {
            return Err(DecodeError::Invalid("onboard memory geometry"));
        }
        if description.profile_count > description.sector_count {
            return Err(DecodeError::Invalid("profile count exceeds sector count"));
        }
        Ok(description)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupportedDpi {
    Range { min: u16, max: u16, step: u16 },
    List(Vec<u16>),
}

impl SupportedDpi {
    /// Payload begins with the sensor index, followed by big-endian values.
    pub fn parse(data: &[u8]) -> Result<Self, DecodeError> {
        require(data, 5)?;
        let values: Vec<u16> = data[1..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .take_while(|value| *value != 0)
            .collect();
        if values.is_empty() {
            return Err(DecodeError::Invalid("empty DPI list"));
        }
        if values.len() >= 3 && values[1] & 0xe000 == 0xe000 {
            let (min, step, max) = (values[0], values[1] & 0x1fff, values[2]);
            if step == 0 || min > max || (max - min) % step != 0 {
                return Err(DecodeError::Invalid("DPI range or step"));
            }
            return Ok(Self::Range { min, max, step });
        }
        if values.iter().any(|value| value & 0xe000 == 0xe000) {
            return Err(DecodeError::Invalid("truncated DPI range marker"));
        }
        Ok(Self::List(values))
    }

    pub fn supports(&self, dpi: u16) -> bool {
        match self {
            Self::Range { min, max, step } => dpi >= *min && dpi <= *max && (dpi - min) % step == 0,
            Self::List(values) => values.contains(&dpi),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurrentDpi {
    pub sensor: u8,
    pub current: u16,
    pub default: u16,
}

impl CurrentDpi {
    pub fn parse(data: &[u8]) -> Result<Self, DecodeError> {
        require(data, 5)?;
        Ok(Self {
            sensor: data[0],
            current: u16::from_be_bytes([data[1], data[2]]),
            default: u16::from_be_bytes([data[3], data[4]]),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportRates(u8);

impl ReportRates {
    /// Bit n permits report interval (n + 1) milliseconds.
    pub fn parse(data: &[u8]) -> Result<Self, DecodeError> {
        require(data, 1)?;
        if data[0] == 0 {
            return Err(DecodeError::Invalid("no supported report intervals"));
        }
        Ok(Self(data[0]))
    }

    pub fn intervals_ms(self) -> Vec<u8> {
        (0..8)
            .filter(|bit| self.0 & (1 << bit) != 0)
            .map(|bit| bit + 1)
            .collect()
    }

    pub fn supports(self, interval_ms: u8) -> bool {
        (1..=8).contains(&interval_ms) && self.0 & (1 << (interval_ms - 1)) != 0
    }
}

pub fn button_count(data: &[u8]) -> Result<u8, DecodeError> {
    require(data, 1)?;
    if !(1..=16).contains(&data[0]) {
        return Err(DecodeError::Invalid(
            "button count exceeds 16-bit spy state",
        ));
    }
    Ok(data[0])
}

pub fn button_mapping(data: &[u8], count: u8) -> Result<Vec<u8>, DecodeError> {
    require(data, usize::from(count))?;
    if data[..usize::from(count)].iter().any(|button| *button > 16) {
        return Err(DecodeError::Invalid("button mapping outside 0..16"));
    }
    Ok(data[..usize::from(count)].to_vec())
}

pub fn button_spy_state(data: &[u8]) -> Result<u16, DecodeError> {
    require(data, 2)?;
    Ok(u16::from_be_bytes([data[0], data[1]]))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub firmware_count: u8,
    pub unit_id: [u8; 4],
    pub transport_bits: u8,
    pub model_id: [u8; 6],
}

impl DeviceIdentity {
    /// HID++ 0x0003 GetDeviceInfo; keep the complete six-byte model ID.
    pub fn parse(data: &[u8]) -> Result<Self, DecodeError> {
        require(data, 13)?;
        if data[0] == 0 || data[0] > 8 {
            return Err(DecodeError::Invalid("firmware entity count exceeds 8"));
        }
        Ok(Self {
            firmware_count: data[0],
            unit_id: data[1..5].try_into().expect("unit ID width"),
            transport_bits: data[6],
            model_id: data[7..13].try_into().expect("model ID width"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareInfo {
    Firmware {
        kind: u8,
        prefix: String,
        major: u8,
        minor: u8,
        build: u16,
    },
    Hardware {
        revision: u8,
    },
    Unknown {
        kind: u8,
        raw: Vec<u8>,
    },
}

impl std::fmt::Display for FirmwareInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Firmware {
                kind,
                prefix,
                major,
                minor,
                build,
            } => {
                write!(
                    f,
                    "{} {}{major:02X}.{minor:02X}",
                    if *kind == 0 { "firmware" } else { "bootloader" },
                    prefix.trim_end_matches('\0')
                )?;
                if *build != 0 {
                    write!(f, ".B{build:04X}")?;
                }
                Ok(())
            }
            Self::Hardware { revision } => write!(f, "hardware revision {revision}"),
            Self::Unknown { kind, raw } => write!(f, "unknown kind {kind}: {raw:02x?}"),
        }
    }
}

impl FirmwareInfo {
    /// HID++ 0x0003 GetFirmwareInfo(index); versions are hexadecimal byte values.
    pub fn parse(data: &[u8]) -> Result<Self, DecodeError> {
        require(data, 2)?;
        let kind = data[0] & 0x0f;
        match kind {
            0 | 1 => {
                require(data, 8)?;
                let prefix = std::str::from_utf8(&data[1..4])
                    .map_err(|_| DecodeError::Invalid("firmware prefix is not ASCII"))?;
                if !prefix.is_ascii() {
                    return Err(DecodeError::Invalid("firmware prefix is not ASCII"));
                }
                Ok(Self::Firmware {
                    kind,
                    prefix: prefix.to_owned(),
                    major: data[4],
                    minor: data[5],
                    build: u16::from_be_bytes([data[6], data[7]]),
                })
            }
            2 => Ok(Self::Hardware { revision: data[1] }),
            _ => Ok(Self::Unknown {
                kind,
                raw: data.to_vec(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_onboard_description_and_profile_geometry() {
        let payload = [1, 2, 1, 5, 5, 11, 16, 0, 255, 10, 1];
        let value = OnboardDescription::parse(&payload).unwrap();
        assert_eq!(value.profile_format, 2);
        assert_eq!(value.button_count, 11);
        assert_eq!(value.sector_count, 16);
        assert_eq!(value.sector_size, 255);
        assert!(OnboardDescription::parse(&[1, 2, 1]).is_err());
        assert!(OnboardDescription::parse(&[1, 2, 1, 17, 5, 11, 16, 0, 255, 10, 1]).is_err());
    }

    #[test]
    fn live_dpi_range_and_current_value() {
        let range = SupportedDpi::parse(&[0, 0, 100, 0xe0, 50, 100, 0, 0, 0]).unwrap();
        assert_eq!(
            range,
            SupportedDpi::Range {
                min: 100,
                max: 25_600,
                step: 50
            }
        );
        assert!(range.supports(1600));
        assert!(!range.supports(1625));
        let current = CurrentDpi::parse(&[0, 0x06, 0x40, 0x03, 0xe8]).unwrap();
        assert_eq!(current.current, 1600);
        assert_eq!(current.default, 1000);
        assert!(SupportedDpi::parse(&[0, 0, 100, 0xe0, 0, 100, 0]).is_err());
    }

    #[test]
    fn firmware_identity_checks_bounds_and_versions() {
        let identity =
            DeviceIdentity::parse(&[3, 1, 2, 3, 4, 0, 8, 0xc0, 0x8b, 0, 0, 0, 0]).unwrap();
        assert_eq!(identity.firmware_count, 3);
        assert_eq!(identity.unit_id, [1, 2, 3, 4]);
        assert_eq!(identity.model_id[..2], [0xc0, 0x8b]);
        assert!(DeviceIdentity::parse(&[9; 13]).is_err());
        assert!(DeviceIdentity::parse(&[3; 12]).is_err());
        assert_eq!(
            FirmwareInfo::parse(&[0, b'U', b'1', b' ', 0x69, 0, 0, 0]).unwrap(),
            FirmwareInfo::Firmware {
                kind: 0,
                prefix: "U1 ".into(),
                major: 0x69,
                minor: 0,
                build: 0,
            }
        );
        assert_eq!(
            FirmwareInfo::parse(&[0, b'U', b'1', 0, 0x69, 0, 0, 0x10])
                .unwrap()
                .to_string(),
            "firmware U169.00.B0010"
        );
        assert_eq!(
            FirmwareInfo::parse(&[2, 5]).unwrap(),
            FirmwareInfo::Hardware { revision: 5 }
        );
        assert!(FirmwareInfo::parse(&[0, b'U']).is_err());
        assert!(FirmwareInfo::parse(&[0, 0xff, 0, 0, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn live_rate_and_button_capabilities() {
        let rates = ReportRates::parse(&[0x8b]).unwrap();
        assert_eq!(rates.intervals_ms(), [1, 2, 4, 8]);
        assert!(rates.supports(1));
        assert!(!rates.supports(3));
        assert_eq!(button_count(&[11]).unwrap(), 11);
        assert_eq!(
            button_mapping(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11], 11).unwrap()[10],
            11
        );
        assert_eq!(button_spy_state(&[0x04, 0x01]).unwrap(), 0x0401);
        assert!(button_mapping(&[17], 1).is_err());
    }
}
