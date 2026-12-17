//! Offline, read-only decoding of referenced onboard macro format-1 sectors.
//! No macro on the current active G502 profile has been observed; unsupported opcodes fail closed.

use std::collections::BTreeSet;

use super::profile::{sector_crc_valid, BindingLayer, Profile, SECTOR_SIZE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacroReference {
    pub layer: BindingLayer,
    pub slot: usize,
    pub page: u8,
    pub offset: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroStep {
    Nop,
    Delay(u16),
    KeyPress { modifiers: u8, key: u8 },
    KeyRelease { modifiers: u8, key: u8 },
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroError {
    InvalidButtonCount,
    InvalidSector,
    InvalidAddress,
    Truncated,
    Cycle,
    TooLong,
    UnsupportedOpcode(u8),
}

/// The first two bytes of a macro binding select the memory page; the fourth is
/// its offset within the 16-byte macro chunk. Other bindings remain opaque.
pub fn references(profile: &Profile, button_count: u8) -> Result<Vec<MacroReference>, MacroError> {
    if button_count == 0 || button_count > 16 {
        return Err(MacroError::InvalidButtonCount);
    }
    let mut result = Vec::new();
    for layer in [BindingLayer::Normal, BindingLayer::Alternate] {
        for slot in 0..usize::from(button_count) {
            let binding = profile
                .binding(layer, slot)
                .map_err(|_| MacroError::InvalidAddress)?;
            if binding[0] == 0 {
                if binding[2] != 0 || binding[3] >= 16 {
                    return Err(MacroError::InvalidAddress);
                }
                result.push(MacroReference {
                    layer,
                    slot,
                    page: binding[1],
                    offset: binding[3],
                });
            }
        }
    }
    Ok(result)
}

/// Decode only macro format 1, from a complete CRC-checked bank of raw 255-byte
/// sectors. The macro stream occupies the first 16 bytes on each referenced page;
/// reaching the end of a chunk continues at offset zero on the next page.
pub fn decode_format1(
    pages: &[Vec<u8>],
    reference: MacroReference,
) -> Result<Vec<MacroStep>, MacroError> {
    let (mut page, mut offset) = (usize::from(reference.page), usize::from(reference.offset));
    let mut visited = BTreeSet::new();
    let mut result = Vec::new();
    for _ in 0..64 {
        if page == 0 || page >= pages.len() || offset >= 16 {
            return Err(MacroError::InvalidAddress);
        }
        let sector = &pages[page];
        if sector.len() != SECTOR_SIZE || !sector_crc_valid(sector) {
            return Err(MacroError::InvalidSector);
        }
        if !visited.insert((page, offset)) {
            return Err(MacroError::Cycle);
        }
        let opcode = sector[offset];
        let width = match opcode {
            0x00 | 0xff => 1,
            0x40 | 0x43 | 0x44 | 0x60 => 3,
            _ => return Err(MacroError::UnsupportedOpcode(opcode)),
        };
        if offset + width > 16 {
            return Err(MacroError::Truncated);
        }
        if opcode == 0x60 {
            let target_offset = usize::from(sector[offset + 1]);
            page = usize::from(sector[offset + 2]);
            offset = target_offset;
            continue;
        }
        let step = match opcode {
            0x00 => MacroStep::Nop,
            0x40 => MacroStep::Delay(u16::from_be_bytes([sector[offset + 1], sector[offset + 2]])),
            0x43 => MacroStep::KeyPress {
                modifiers: sector[offset + 1],
                key: sector[offset + 2],
            },
            0x44 => MacroStep::KeyRelease {
                modifiers: sector[offset + 1],
                key: sector[offset + 2],
            },
            0xff => MacroStep::End,
            _ => unreachable!(),
        };
        result.push(step);
        if step == MacroStep::End {
            return Ok(result);
        }
        offset += width;
        if offset >= 16 {
            page += 1;
            offset = 0;
        }
    }
    Err(MacroError::TooLong)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sector(chunk: &[u8]) -> Vec<u8> {
        let mut bytes = [0; SECTOR_SIZE];
        bytes[..chunk.len()].copy_from_slice(chunk);
        super::super::profile::finalize_sector_crc(&mut bytes);
        bytes.to_vec()
    }

    #[test]
    fn reads_referenced_keys_across_pages_and_rejects_loops() {
        let mut profile_bytes = [0; SECTOR_SIZE];
        profile_bytes[32..160].fill(0xff);
        let mut profile = Profile::parse_format2(2, &profile_bytes).unwrap();
        profile
            .set_binding(BindingLayer::Normal, 5, [0, 6, 0, 0])
            .unwrap();
        assert_eq!(
            references(&profile, 11).unwrap(),
            [MacroReference {
                layer: BindingLayer::Normal,
                slot: 5,
                page: 6,
                offset: 0,
            }]
        );
        let mut pages = vec![sector(&[]); 8];
        pages[6] = sector(&[0x43, 0, 0x68, 0x44, 0, 0x68, 0x60, 0, 7]);
        pages[7] = sector(&[0x40, 0, 50, 0xff]);
        let reference = references(&profile, 11).unwrap()[0];
        assert_eq!(
            decode_format1(&pages, reference).unwrap(),
            [
                MacroStep::KeyPress {
                    modifiers: 0,
                    key: 0x68
                },
                MacroStep::KeyRelease {
                    modifiers: 0,
                    key: 0x68
                },
                MacroStep::Delay(50),
                MacroStep::End,
            ]
        );
        pages[7] = sector(&[0x60, 0, 6]);
        assert_eq!(decode_format1(&pages, reference), Err(MacroError::Cycle));
    }

    #[test]
    fn fails_closed_on_invalid_macro_geometry_and_opcode() {
        let mut pages = vec![sector(&[]); 7];
        let reference = MacroReference {
            layer: BindingLayer::Normal,
            slot: 0,
            page: 6,
            offset: 0,
        };
        assert_eq!(
            references(&Profile::parse_format2(2, &sector(&[])).unwrap(), 17),
            Err(MacroError::InvalidButtonCount)
        );
        pages[6] = vec![0xff; SECTOR_SIZE];
        assert_eq!(
            decode_format1(&pages, reference),
            Err(MacroError::InvalidSector)
        );
        pages[6] = sector(&[0x41]);
        assert_eq!(
            decode_format1(&pages, reference),
            Err(MacroError::UnsupportedOpcode(0x41))
        );
        pages[6] = sector(&[0x60, 16, 6]);
        assert_eq!(
            decode_format1(&pages, reference),
            Err(MacroError::InvalidAddress)
        );
        pages[6] = sector(&[0xff]);
        assert_eq!(decode_format1(&pages, reference).unwrap(), [MacroStep::End]);
    }
}
