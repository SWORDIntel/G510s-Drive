//! One HID++ transaction per step for visible-LCD telemetry; the owner admits clients between steps.
use super::*;

#[derive(Debug, Clone)]
enum Phase {
    DpiFeature,
    DpiCount,
    DpiList,
    DpiCurrent,
    RateFeature,
    RateList,
    RateCurrent,
    OnboardFeature,
    Description,
    Mode,
    Active,
    Index,
    CachedDirectory(usize),
    CachedProfile,
    Sector { page: u8, pass: u8, block: usize },
    FinalMode,
    FinalActive,
    FinalIndex,
}

/// Fully validated status, published only after the last selector check.
pub struct DeckReading {
    pub supported: SupportedDpi,
    pub dpi: CurrentDpi,
    pub rates: ReportRates,
    pub interval: u8,
    pub onboard: OnboardTelemetry,
}

pub struct DeckPoll {
    phase: Phase,
    previous: Option<OnboardTelemetry>,
    caps: Option<(SupportedDpi, ReportRates)>,
    dpi_feature: u8,
    rate_feature: u8,
    onboard_feature: u8,
    supported: Option<SupportedDpi>,
    dpi: Option<CurrentDpi>,
    rates: Option<ReportRates>,
    interval: u8,
    desc: Option<OnboardDescription>,
    state: (u8, u8, u8, u8),
    directory: [u8; SECTOR_SIZE],
    first_pass: [u8; SECTOR_SIZE],
    sector: [u8; SECTOR_SIZE],
    pages: Vec<u8>,
    profiles: Vec<OnboardProfileStage>,
    headers: Vec<(u8, [u8; 16])>,
}

impl DeckPoll {
    pub fn new(
        previous: Option<OnboardTelemetry>,
        caps: Option<(SupportedDpi, ReportRates)>,
    ) -> Self {
        Self {
            phase: Phase::DpiFeature,
            previous,
            caps,
            dpi_feature: 0,
            rate_feature: 0,
            onboard_feature: 0,
            supported: None,
            dpi: None,
            rates: None,
            interval: 0,
            desc: None,
            state: (0, 0, 0, 0),
            directory: [0; SECTOR_SIZE],
            first_pass: [0; SECTOR_SIZE],
            sector: [0; SECTOR_SIZE],
            pages: Vec::new(),
            profiles: Vec::new(),
            headers: Vec::new(),
        }
    }

    fn finish(&mut self, onboard: OnboardTelemetry) -> DeckReading {
        DeckReading {
            supported: self.supported.take().expect("DPI capability checked"),
            dpi: self.dpi.take().expect("live DPI checked"),
            rates: self.rates.take().expect("rate capability checked"),
            interval: self.interval,
            onboard,
        }
    }

    fn full(&mut self) {
        self.previous = None;
        self.phase = Phase::Sector {
            page: 0,
            pass: 0,
            block: 0,
        };
    }

    fn checked_state(&self) -> Result<(), Error> {
        let (mode, memory, page, _) = self.state;
        let desc = self.desc.expect("validated description");
        if mode == 1
            && ((memory == 0 && (page == 0 || page >= desc.sector_count))
                || (memory == 1 && (page == 0 || page > desc.rom_profile_count)))
        {
            return Err(Error::Protocol("active profile outside advertised bank"));
        }
        Ok(())
    }

    fn finish_sector(&mut self, page: u8) -> Result<(), Error> {
        if page == 0 {
            if !sector_crc_valid(&self.sector) {
                return Err(Error::Protocol("onboard directory CRC mismatch"));
            }
            self.directory = self.sector;
            let desc = self.desc.expect("validated description");
            let entries =
                parse_directory(&self.directory, 0, desc.profile_count, desc.sector_count)
                    .map_err(|_| Error::Protocol("invalid onboard directory"))?;
            self.pages = entries
                .into_iter()
                .filter(|entry| entry.enabled)
                .map(|entry| entry.page)
                .collect();
        } else {
            let desc = self.desc.expect("validated description");
            let profile = Profile::parse_format2(desc.profile_format, &self.sector)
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
            self.headers
                .push((page, self.sector[..16].try_into().expect("header width")));
            self.profiles.push(OnboardProfileStage { page, stages });
            self.pages.remove(0);
        }
        self.phase = if let Some(&page) = self.pages.first() {
            Phase::Sector {
                page,
                pass: 0,
                block: 0,
            }
        } else {
            Phase::FinalMode
        };
        Ok(())
    }

    /// Each invocation sends no more than one query. A completed reading is atomic;
    /// on error the caller discards both the in-flight scan and cached connection.
    pub fn step<T: ReportTransport>(
        &mut self,
        device: &mut Device<T>,
    ) -> Result<Option<DeckReading>, Error> {
        match self.phase.clone() {
            Phase::DpiFeature => {
                self.dpi_feature = feature(device, 0x2201)?;
                self.phase = if let Some((supported, _)) = &self.caps {
                    self.supported = Some(supported.clone());
                    Phase::DpiCurrent
                } else {
                    Phase::DpiCount
                };
            }
            Phase::DpiCount => {
                if first(&device.query(self.dpi_feature, 0, &[])?)? != 1 {
                    return Err(Error::Protocol("expected exactly one DPI sensor"));
                }
                self.phase = Phase::DpiList;
            }
            Phase::DpiList => {
                let list = device.query(self.dpi_feature, 1, &[0])?;
                if first(&list)? != 0 {
                    return Err(Error::Protocol("DPI list sensor mismatch"));
                }
                self.supported = Some(decoded(SupportedDpi::parse(&list))?);
                self.phase = Phase::DpiCurrent;
            }
            Phase::DpiCurrent => {
                let dpi = decoded(CurrentDpi::parse(&device.query(
                    self.dpi_feature,
                    2,
                    &[0],
                )?))?;
                if dpi.sensor != 0 {
                    return Err(Error::Protocol("current DPI sensor mismatch"));
                }
                self.dpi = Some(dpi);
                self.phase = Phase::RateFeature;
            }
            Phase::RateFeature => {
                self.rate_feature = feature(device, 0x8060)?;
                self.phase = if let Some((_, rates)) = self.caps.as_ref() {
                    self.rates = Some(*rates);
                    Phase::RateCurrent
                } else {
                    Phase::RateList
                };
            }
            Phase::RateList => {
                self.rates = Some(decoded(ReportRates::parse(&device.query(
                    self.rate_feature,
                    0,
                    &[],
                )?))?);
                self.phase = Phase::RateCurrent;
            }
            Phase::RateCurrent => {
                self.interval = first(&device.query(self.rate_feature, 1, &[])?)?;
                if !self
                    .rates
                    .expect("rate bitmap checked")
                    .supports(self.interval)
                {
                    return Err(Error::Protocol("current report interval unsupported"));
                }
                self.phase = Phase::OnboardFeature;
            }
            Phase::OnboardFeature => {
                self.onboard_feature = feature(device, 0x8100)?;
                self.phase = if self.previous.is_some() {
                    Phase::Mode
                } else {
                    Phase::Description
                };
            }
            Phase::Description => {
                let desc = decoded(OnboardDescription::parse(&device.query(
                    self.onboard_feature,
                    0,
                    &[],
                )?))?;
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
                self.desc = Some(desc);
                self.phase = Phase::Mode;
            }
            Phase::Mode | Phase::FinalMode => {
                let mode = first(&device.query(self.onboard_feature, 2, &[])?)?;
                if !matches!(mode, 1 | 2) {
                    return Err(Error::Protocol("unknown onboard mode"));
                }
                if matches!(self.phase, Phase::FinalMode) {
                    if mode != self.state.0 {
                        if self.previous.is_some() {
                            self.previous = None;
                            self.phase = Phase::Description;
                        } else {
                            return Err(Error::Protocol("onboard state changed during telemetry"));
                        }
                    } else {
                        self.phase = Phase::FinalActive;
                    }
                } else {
                    self.state.0 = mode;
                    self.phase = Phase::Active;
                }
            }
            Phase::Active | Phase::FinalActive => {
                let active = device.query(self.onboard_feature, 4, &[])?;
                if active.len() < 2 || active[0] > 1 {
                    return Err(Error::Protocol("invalid active profile address"));
                }
                match self.phase {
                    Phase::FinalActive => {
                        if (active[0], active[1]) != (self.state.1, self.state.2) {
                            if self.previous.is_some() {
                                self.previous = None;
                                self.phase = Phase::Description;
                            } else {
                                return Err(Error::Protocol(
                                    "onboard state changed during telemetry",
                                ));
                            }
                        } else {
                            self.phase = Phase::FinalIndex;
                        }
                    }
                    _ => {
                        self.state.1 = active[0];
                        self.state.2 = active[1];
                        self.phase = Phase::Index;
                    }
                }
            }
            Phase::Index | Phase::FinalIndex => {
                let dpi_index = first(&device.query(self.onboard_feature, 11, &[])?)?;
                if dpi_index >= 5 {
                    return Err(Error::Protocol("invalid current DPI index"));
                }
                if matches!(self.phase, Phase::FinalIndex) {
                    if dpi_index != self.state.3 {
                        if self.previous.is_some() {
                            self.previous = None;
                            self.phase = Phase::Description;
                            return Ok(None);
                        }
                        return Err(Error::Protocol("onboard state changed during telemetry"));
                    }
                    if let Some(mut snapshot) = self.previous.take() {
                        snapshot.current_dpi_index = dpi_index;
                        return Ok(Some(self.finish(snapshot)));
                    }
                    let desc = self.desc.expect("validated description");
                    let onboard = OnboardTelemetry {
                        mode: self.state.0,
                        active_memory_type: self.state.1,
                        active_page: self.state.2,
                        current_dpi_index: self.state.3,
                        profile_count: desc.profile_count,
                        profiles: std::mem::take(&mut self.profiles),
                        directory_header: self.directory[..32].try_into().expect("header width"),
                        profile_headers: std::mem::take(&mut self.headers),
                    };
                    return Ok(Some(self.finish(onboard)));
                }
                self.state.3 = dpi_index;
                if let Some(snapshot) = &self.previous {
                    if (self.state.0, self.state.1, self.state.2)
                        == (
                            snapshot.mode,
                            snapshot.active_memory_type,
                            snapshot.active_page,
                        )
                    {
                        self.phase = Phase::CachedDirectory(0);
                    } else {
                        self.previous = None;
                        self.phase = Phase::Description;
                    }
                } else {
                    self.checked_state()?;
                    self.full();
                }
            }
            Phase::CachedDirectory(part) => {
                let snapshot = self.previous.as_ref().expect("cached directory");
                let block =
                    device.query_long(self.onboard_feature, 5, &[0, 0, 0, (part * 16) as u8])?;
                if block != snapshot.directory_header[part * 16..part * 16 + 16] {
                    self.previous = None;
                    self.phase = Phase::Description;
                } else if (part + 1) * 16 < if snapshot.profile_count <= 3 { 16 } else { 32 } {
                    self.phase = Phase::CachedDirectory(part + 1);
                } else if snapshot.profile_headers.iter().any(|(page, _)| {
                    snapshot.active_memory_type == 0 && *page == snapshot.active_page
                }) {
                    self.phase = Phase::CachedProfile;
                } else {
                    self.phase = Phase::FinalMode;
                }
            }
            Phase::CachedProfile => {
                let snapshot = self.previous.as_ref().expect("cached profile");
                let expected = snapshot
                    .profile_headers
                    .iter()
                    .find(|(page, _)| *page == snapshot.active_page)
                    .expect("active profile header")
                    .1;
                let block =
                    device.query_long(self.onboard_feature, 5, &[0, snapshot.active_page, 0, 0])?;
                if block == expected {
                    self.phase = Phase::FinalMode;
                } else {
                    self.previous = None;
                    self.phase = Phase::Description;
                }
            }
            Phase::Sector { page, pass, block } => {
                let pos = block * 16;
                let offset = pos.min(SECTOR_SIZE - 16);
                let data =
                    device.query_long(self.onboard_feature, 5, &[0, page, 0, offset as u8])?;
                let target = if pass == 0 {
                    &mut self.first_pass
                } else {
                    &mut self.sector
                };
                if data.len() != 16 || (offset < pos && target[offset..pos] != data[..pos - offset])
                {
                    return Err(Error::Protocol(
                        "incomplete or unstable onboard sector block",
                    ));
                }
                target[offset..offset + 16].copy_from_slice(&data);
                if block < 15 {
                    self.phase = Phase::Sector {
                        page,
                        pass,
                        block: block + 1,
                    };
                } else if pass == 0 {
                    self.phase = Phase::Sector {
                        page,
                        pass: 1,
                        block: 0,
                    };
                } else {
                    if self.first_pass != self.sector {
                        return Err(Error::Protocol("onboard sector changed between reads"));
                    }
                    self.finish_sector(page)?;
                }
            }
        }
        Ok(None)
    }
}
