//! Single HID++ configuration owner and G510 LCD companion for the G502 HERO.
//! Normal pointer and F13 keyboard events remain owned by Linux and the desktop.
use g510::g502::features::{ReportRates, SupportedDpi};
use g510::g502::runtime::{
    cycle_dpi_stage, cycle_onboard_profile, ensure_dpi_led_on, led_zone_details, led_zones,
    onboard_telemetry, report_rate, sensor_dpi, set_report_rate, set_sensor_dpi,
    set_zone_rgb_checked, zone_effect, DeckPoll, DeckReading, LedZoneDetails, OnboardTelemetry,
};
use g510::g502::{find_device, Device, HidrawTransport, ReportTransport};
use g510::ipc::{send_ipc_request, IpcRequest};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

const PAGE_ID: &str = "g502_hero";
const STANDARD_DPI: [u16; 7] = [400, 800, 1200, 1600, 2400, 3200, 6400];
const KBD_COLOR: &str = "/sys/class/leds/g15::kbd_backlight/multi_intensity";
static SHUTDOWN: AtomicBool = AtomicBool::new(false);
#[path = "g502d/owner_gate.rs"]
mod owner_gate;

extern "C" fn stop(_: libc::c_int) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

fn runtime_dir() -> io::Result<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let dir = PathBuf::from(format!("/run/user/{uid}"));
    let meta = fs::metadata(&dir)?;
    use std::os::unix::fs::MetadataExt;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unsafe G502 runtime directory",
        ));
    }
    Ok(dir)
}

fn parse_unit_states(output: &str) -> io::Result<(&str, &str)> {
    let mut active = None;
    let mut file = None;
    for line in output.lines() {
        if let Some(value) = line.strip_prefix("ActiveState=") {
            if active.replace(value).is_some() {
                return Err(io::Error::other("duplicate ActiveState"));
            }
        } else if let Some(value) = line.strip_prefix("UnitFileState=") {
            if file.replace(value).is_some() {
                return Err(io::Error::other("duplicate UnitFileState"));
            }
        }
    }
    match (active, file) {
        (Some(active), Some(file)) if !active.is_empty() && !file.is_empty() => Ok((active, file)),
        _ => Err(io::Error::other("incomplete systemd unit state")),
    }
}

fn unit_states(unit: &str, user: bool) -> io::Result<(String, String)> {
    let mut command = Command::new("systemctl");
    if user {
        command.arg("--user");
    }
    let output = command
        .args([
            "show",
            "--property=ActiveState",
            "--property=UnitFileState",
            unit,
        ])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("cannot inspect {unit} state")));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| io::Error::other("invalid systemd state"))?;
    let (active, file) = parse_unit_states(text)?;
    Ok((active.into(), file.into()))
}

/// ratbagd's system D-Bus service can restart it on demand. Inactive alone is insufficient.
fn validate_ownership(ratbag: &str, masked: &str, deck: &str, deck_masked: &str) -> io::Result<()> {
    if ratbag != "inactive" || masked != "masked" || deck != "inactive" || deck_masked != "masked" {
        return Err(io::Error::other(format!(
            "G502 ownership unavailable: ratbagd={ratbag} ({masked}), Python deck={deck} ({deck_masked}); mask and stop both old owners only in a coordinated cutover"
        )));
    }
    Ok(())
}

fn ownership_ready_via_systemctl() -> io::Result<()> {
    let (ratbag, masked) = unit_states("ratbagd.service", false)?;
    let (deck, deck_masked) = unit_states("g510-g502-deck.service", true)?;
    validate_ownership(&ratbag, &masked, &deck, &deck_masked)
}

fn ownership_ready() -> io::Result<()> {
    let ((ratbag, masked), (deck, deck_masked)) = owner_gate::states()?;
    validate_ownership(&ratbag, &masked, &deck, &deck_masked)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Status,
    LedStatus,
    SetDpi { dpi: u16 },
    SetRate { interval_ms: u8 },
    SetRgb { rgb: [u8; 3] },
    CycleDpi,
    CycleProfile,
}

#[derive(Serialize)]
struct Response {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn read_rgb(path: &Path) -> io::Result<[u8; 3]> {
    let raw = fs::read_to_string(path)?;
    if raw.len() > 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "keyboard RGB exceeds 32 bytes",
        ));
    }
    let channels: Vec<_> = raw.split_whitespace().map(str::parse::<u8>).collect();
    if let [Ok(r), Ok(g), Ok(b)] = channels.as_slice() {
        Ok([*r, *g, *b])
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid keyboard RGB",
        ))
    }
}

fn next_standard_dpi(current: u16, supported: &SupportedDpi) -> io::Result<u16> {
    let steps: Vec<_> = STANDARD_DPI
        .into_iter()
        .filter(|dpi| supported.supports(*dpi))
        .collect();
    if steps.is_empty() {
        return Err(io::Error::other("no supported standard DPI step"));
    }
    Ok(steps
        .iter()
        .position(|dpi| *dpi == current)
        .map(|pos| steps[(pos + 1) % steps.len()])
        .unwrap_or_else(|| {
            if supported.supports(1600) {
                1600
            } else {
                steps[0]
            }
        }))
}

fn cycle_dpi<T: ReportTransport>(device: &mut Device<T>) -> io::Result<(u8, u16)> {
    let state = onboard_telemetry(device).map_err(io::Error::other)?;
    if state.mode != 1 || state.active_memory_type != 0 {
        return Err(io::Error::other(
            "DPI cycling requires a writable onboard profile",
        ));
    }
    let profile = state
        .profiles
        .iter()
        .find(|profile| profile.page == state.active_page)
        .ok_or_else(|| io::Error::other("active onboard profile is not enabled"))?;
    if profile.stages.iter().filter(|dpi| **dpi != 0).count() > 1 {
        return cycle_dpi_stage(device, 1).map_err(io::Error::other);
    }
    let (supported, current) = sensor_dpi(device).map_err(io::Error::other)?;
    let dpi = next_standard_dpi(current.current, &supported)?;
    let again = onboard_telemetry(device).map_err(io::Error::other)?;
    if again != state {
        return Err(io::Error::other("onboard state changed before DPI cycling"));
    }
    set_sensor_dpi(device, dpi).map_err(io::Error::other)?;
    Ok((u8::MAX, dpi)) // custom RAM-only step outside the onboard stage table
}

fn matching_stage(stages: &[u16; 5], dpi: u16) -> Option<usize> {
    let mut matches = stages
        .iter()
        .enumerate()
        .filter(|(_, stage)| **stage == dpi && dpi != 0);
    let (index, _) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(stages[..=index].iter().filter(|stage| **stage != 0).count())
}

fn status_json(
    supported: &SupportedDpi,
    dpi: g510::g502::features::CurrentDpi,
    rates: ReportRates,
    interval: u8,
    onboard: &OnboardTelemetry,
) -> serde_json::Value {
    let active = onboard
        .profiles
        .iter()
        .find(|profile| profile.page == onboard.active_page);
    let stages: Vec<_> = active
        .map(|profile| {
            profile
                .stages
                .iter()
                .copied()
                .filter(|dpi| *dpi != 0)
                .collect()
        })
        .unwrap_or_default();
    let position = active.and_then(|profile| matching_stage(&profile.stages, dpi.current));
    json!({"dpi": dpi.current, "default_dpi": dpi.default,
        "interval_ms": interval, "rates_ms": rates.intervals_ms(),
        "supported_dpi": format!("{supported:?}"),
        "mode": onboard.mode, "memory_type": onboard.active_memory_type,
        "page": onboard.active_page, "profile_count": onboard.profile_count,
        "stage": position, "reported_stage_index": onboard.current_dpi_index,
        "stage_count": stages.len(), "stages": stages})
}

fn refresh_marker_due(published_at: Option<Instant>, already_marked: bool) -> bool {
    !already_marked && published_at.is_none_or(|when| when.elapsed() >= Duration::from_secs(1))
}

fn gated_deck_step<'a, T: ReportTransport + 'a>(
    poll: &mut DeckPoll,
    gate: impl FnOnce() -> io::Result<()>,
    open: impl FnOnce() -> io::Result<&'a mut Device<T>>,
) -> io::Result<Option<DeckReading>> {
    gate()?;
    if SHUTDOWN.load(Ordering::SeqCst) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    poll.step(open()?).map_err(io::Error::other)
}

struct Owner {
    device: Option<Device<HidrawTransport>>,
    color: Option<[u8; 3]>,
    rgb_details: Option<[LedZoneDetails; 2]>,
    deck_telemetry: Option<OnboardTelemetry>,
    deck_caps: Option<(SupportedDpi, ReportRates)>,
    deck_poll: Option<DeckPoll>,
    deck_visible: bool,
    deck_published_at: Option<Instant>,
    deck_pending_marked: bool,
    led_checked: Option<Instant>,
    override_until: Option<Instant>,
    color_retry_after: Option<Instant>,
    registered: bool,
    read_only: bool,
    last_key: Option<(SystemTime, String, usize)>,
}

impl Owner {
    fn new(read_only: bool) -> Self {
        Self {
            device: None,
            color: None,
            rgb_details: None,
            deck_telemetry: None,
            deck_caps: None,
            deck_poll: None,
            deck_visible: false,
            deck_published_at: None,
            deck_pending_marked: false,
            led_checked: None,
            override_until: None,
            color_retry_after: None,
            registered: false,
            read_only,
            last_key: key_event(),
        }
    }

    fn device(&mut self) -> io::Result<&mut Device<HidrawTransport>> {
        if self.device.is_none() {
            let path = find_device()?;
            let mut device = Device::new(HidrawTransport::open(&path)?);
            device.protocol_version().map_err(io::Error::other)?;
            self.device = Some(device);
            self.color = None;
            self.rgb_details = None;
            self.deck_telemetry = None;
            self.deck_caps = None;
            self.deck_poll = None;
            self.led_checked = None;
        }
        Ok(self.device.as_mut().expect("connected"))
    }

    fn show_connection_error(&mut self, error: &io::Error) {
        if self.deck_visible && !SHUTDOWN.load(Ordering::SeqCst) {
            self.publish_status(Err(io::Error::other(error.to_string())));
        }
    }

    fn handle(&mut self, request: Request) -> io::Result<serde_json::Value> {
        if self.read_only && !matches!(request, Request::Status | Request::LedStatus) {
            return Err(io::Error::other(
                "G502 owner is in read-only validation mode",
            ));
        }
        // A D-Bus activation or a restarted deck revokes permission before every transaction.
        if let Err(error) = ownership_ready() {
            self.device = None;
            self.deck_poll = None;
            self.deck_telemetry = None;
            self.deck_caps = None;
            self.color = None;
            self.rgb_details = None;
            self.led_checked = None;
            self.show_connection_error(&error);
            return Err(error);
        }
        if matches!(request, Request::SetRgb { .. }) && self.rgb_details.is_none() {
            let prepared = (|| {
                let device = self.device()?;
                let (zones, caps) = led_zones(device).map_err(io::Error::other)?;
                if zones != 2 || caps & (2 | 8) != 0 {
                    return Err(io::Error::other("two readable RGB zones required"));
                }
                let details = [
                    led_zone_details(device, 0).map_err(io::Error::other)?,
                    led_zone_details(device, 1).map_err(io::Error::other)?,
                ];
                if details.iter().any(|zone| {
                    !zone
                        .effects
                        .iter()
                        .any(|effect| effect.len() >= 4 && effect[2..4] == [0, 1])
                }) {
                    return Err(io::Error::other("fixed RGB effect missing from one zone"));
                }
                Ok(details)
            })();
            match prepared {
                Ok(details) => self.rgb_details = Some(details),
                Err(error) => {
                    self.device = None;
                    self.deck_telemetry = None;
                    self.deck_caps = None;
                    self.deck_poll = None;
                    self.color = None;
                    self.rgb_details = None;
                    self.led_checked = None;
                    self.show_connection_error(&error);
                    return Err(error);
                }
            }
        }
        let rgb_details = self.rgb_details.clone();
        let changes_status = matches!(
            request,
            Request::SetDpi { .. }
                | Request::SetRate { .. }
                | Request::CycleDpi
                | Request::CycleProfile
        );
        let ensure_indicator = self.led_checked.is_none();
        let rgb_request = matches!(request, Request::SetRgb { .. });
        let outcome = (|| {
            self.device()?;
            let device = self.device.as_mut().expect("connected");
            match request {
                Request::Status => {
                    let (supported, dpi) = sensor_dpi(device).map_err(io::Error::other)?;
                    let (rates, interval) = report_rate(device).map_err(io::Error::other)?;
                    let onboard = onboard_telemetry(device).map_err(io::Error::other)?;
                    Ok(status_json(&supported, dpi, rates, interval, &onboard))
                }
                Request::LedStatus => {
                    let (zones, caps) = led_zones(device).map_err(io::Error::other)?;
                    if zones != 2 || caps & (2 | 8) != 0 {
                        return Err(io::Error::other("two readable LED zones required"));
                    }
                    let effects: Vec<_> = (0..zones)
                        .map(|zone| zone_effect(device, zone).map_err(io::Error::other))
                        .collect::<io::Result<_>>()?;
                    Ok(json!({"zone_0": effects[0], "zone_1": effects[1]}))
                }
                Request::SetDpi { dpi } => {
                    set_sensor_dpi(device, dpi).map_err(io::Error::other)?;
                    Ok(json!({"dpi": dpi}))
                }
                Request::SetRate { interval_ms } => {
                    set_report_rate(device, interval_ms).map_err(io::Error::other)?;
                    Ok(json!({"interval_ms": interval_ms}))
                }
                Request::SetRgb { rgb } => {
                    for details in rgb_details.as_ref().expect("RGB preflight") {
                        set_zone_rgb_checked(device, details, rgb).map_err(|error| {
                            io::Error::other(format!(
                                "RGB zone {} write/readback: {error}",
                                details.zone
                            ))
                        })?;
                    }
                    if ensure_indicator {
                        ensure_dpi_led_on(device).map_err(|error| {
                            io::Error::other(format!("DPI LED ownership: {error}"))
                        })?;
                        self.led_checked = Some(Instant::now());
                    }
                    self.color = Some(rgb);
                    Ok(json!({"rgb": rgb, "persistent": false}))
                }
                Request::CycleDpi => {
                    let (slot, dpi) = cycle_dpi(device)?;
                    Ok(json!({"slot": if slot == u8::MAX { None } else { Some(slot) }, "dpi": dpi}))
                }
                Request::CycleProfile => {
                    let page = cycle_onboard_profile(device).map_err(io::Error::other)?;
                    self.deck_telemetry = None;
                    self.deck_caps = None;
                    self.color = None; // firmware may reset volatile effects on a profile switch
                    self.led_checked = None;
                    Ok(json!({"page": page}))
                }
            }
        })();
        if rgb_request && outcome.is_ok() {
            self.color_retry_after = None;
        }
        if changes_status && outcome.is_ok() && self.deck_visible {
            self.deck_poll = Some(DeckPoll::new(
                self.deck_telemetry.clone(),
                self.deck_caps.clone(),
            ));
            self.deck_published_at = None; // the old DPI/page/rate is known stale after a setter
            self.deck_pending_marked = false;
        }
        if outcome.is_err() {
            self.device = None;
            self.color = None;
            self.rgb_details = None;
            self.deck_telemetry = None;
            self.deck_caps = None;
            self.deck_poll = None;
            self.led_checked = None;
            self.show_connection_error(outcome.as_ref().unwrap_err());
        }
        outcome
    }

    fn deck(&mut self) {
        if !self.registered {
            self.registered = send_ipc_request(&IpcRequest::RegisterPage {
                id: PAGE_ID.into(),
                title: "G502 HERO".into(),
                line1: "INITIALIZING...".into(),
                line2: "Connecting G502 HERO...".into(),
                line3: String::new(),
                bar: Some(0.0),
            })
            .is_ok_and(|response| response.ok);
            if !self.registered {
                return;
            }
        }
        let pages = send_ipc_request(&IpcRequest::ListPages)
            .ok()
            .and_then(|r| r.data);
        let page = pages
            .as_ref()
            .and_then(|p| p.as_array())
            .and_then(|p| p.iter().position(|v| v["id"] == PAGE_ID))
            .map(|p| p + 6);
        let status = send_ipc_request(&IpcRequest::GetStatus)
            .ok()
            .and_then(|r| r.data);
        let visible = page.is_some()
            && page
                == status
                    .as_ref()
                    .and_then(|s| s["active_page"].as_u64())
                    .map(|p| p as usize);
        if let (Some(expected_page), Some((ts, key, event_page))) = (page, key_event()) {
            let event = (ts, key.clone(), event_page);
            if self.last_key.as_ref() != Some(&event) {
                self.last_key = Some(event);
                if !self.read_only && key_matches_page(visible, expected_page, event_page) {
                    let outcome = self.handle(if key == "L3" {
                        Request::CycleDpi
                    } else {
                        Request::CycleProfile
                    });
                    let message = match (key.as_str(), outcome) {
                        ("L3", Ok(data)) => format!("G502 DPI: {}", data["dpi"]),
                        ("L4", Ok(data)) => format!("G502 PROFILE: {}", data["page"]),
                        (_, Err(error)) => format!("G502 {key} ERR: {error}"),
                        _ => unreachable!(),
                    };
                    let _ = send_ipc_request(&IpcRequest::Toast {
                        message,
                        duration_ms: 1500,
                    });
                }
            }
        }
        if !self.read_only {
            if let Ok(rgb) = read_rgb(Path::new(KBD_COLOR)) {
                if !self
                    .override_until
                    .is_some_and(|until| Instant::now() < until)
                    && self.color != Some(rgb)
                    && !self
                        .color_retry_after
                        .is_some_and(|when| Instant::now() < when)
                {
                    if let Err(e) = self.handle(Request::SetRgb { rgb }) {
                        eprintln!("[g502d] color sync: {e}");
                        // shortcut: one failed RGB attempt per 30s; retry on explicit request.
                        self.color_retry_after = Some(Instant::now() + Duration::from_secs(30));
                    }
                }
            }
            if self.color.is_some()
                && self
                    .led_checked
                    .is_some_and(|when| when.elapsed() >= Duration::from_secs(30))
                && ownership_ready().is_ok()
            {
                if let Some(device) = self.device.as_mut() {
                    if let Err(error) = ensure_dpi_led_on(device) {
                        eprintln!("[g502d] DPI indicator ownership: {error}");
                        self.device = None;
                        self.color = None;
                        self.rgb_details = None;
                        self.deck_telemetry = None;
                        self.deck_caps = None;
                        self.deck_poll = None;
                        self.show_connection_error(&io::Error::other(error.to_string()));
                        self.led_checked = None;
                        self.color_retry_after = Some(Instant::now() + Duration::from_secs(30));
                    } else {
                        self.led_checked = Some(Instant::now());
                    }
                }
            }
        }
        self.deck_visible = visible;
        if !visible {
            self.deck_poll = None;
            self.deck_published_at = None;
            self.deck_pending_marked = false;
            return;
        }
        if self.deck_poll.is_none() {
            self.deck_poll = Some(DeckPoll::new(
                self.deck_telemetry.clone(),
                self.deck_caps.clone(),
            ));
        }
    }

    fn deck_probe(&mut self) {
        if self.device.is_none() {
            self.deck_poll = Some(DeckPoll::new(None, None));
        }
        let Some(mut poll) = self.deck_poll.take() else {
            return;
        };
        // The outer loop admits a socket client before every step; all HID++ traffic stays on this thread.
        let result = gated_deck_step(&mut poll, ownership_ready, || self.device());
        match result {
            Ok(Some(DeckReading {
                supported,
                dpi,
                rates,
                interval,
                onboard,
            })) => {
                let status = status_json(&supported, dpi, rates, interval, &onboard);
                self.deck_caps = Some((supported, rates));
                self.deck_telemetry = Some(onboard);
                if self.deck_visible && !SHUTDOWN.load(Ordering::SeqCst) {
                    self.publish_status(Ok(status));
                }
            }
            Ok(None) => self.deck_poll = Some(poll),
            Err(error) => {
                self.device = None;
                self.deck_caps = None;
                self.deck_telemetry = None;
                self.color = None;
                self.rgb_details = None;
                self.led_checked = None;
                if self.deck_visible && !SHUTDOWN.load(Ordering::SeqCst) {
                    self.publish_status(Err(error));
                }
            }
        }
    }

    fn mark_refresh_if_due(&mut self) {
        if self.deck_poll.is_some()
            && refresh_marker_due(self.deck_published_at, self.deck_pending_marked)
        {
            self.publish_pending();
        }
    }

    fn publish_pending(&mut self) {
        self.deck_pending_marked = true;
        if !send_ipc_request(&IpcRequest::UpdatePage {
            id: PAGE_ID.into(),
            title: None,
            line1: Some("G502 HERO: REFRESHING".into()),
            line2: Some("Reading live telemetry".into()),
            line3: Some("RGB: REFRESHING".into()),
            bar: Some(0.0),
        })
        .is_ok_and(|response| response.ok)
        {
            self.registered = false;
        }
    }

    fn publish_status(&mut self, result: io::Result<serde_json::Value>) {
        let valid = result.is_ok();
        let (line1, line2, line3, bar) = match result {
            Ok(status) => {
                let dpi = status["dpi"].as_u64().unwrap_or(0);
                let interval = status["interval_ms"].as_u64().unwrap_or(0);
                let page = status["page"].as_u64().unwrap_or(0);
                let count = status["profile_count"].as_u64().unwrap_or(0);
                let stage = status["stage"].as_u64().unwrap_or(0);
                let total = status["stage_count"].as_u64().unwrap_or(0);
                let rgb = self.color.unwrap_or([0, 0, 0]);
                (
                    format!(
                        "DPI:{dpi:<5} | {}Hz",
                        1000_u64.checked_div(interval).unwrap_or(0)
                    ),
                    format!("Prof:{page}/{count} | Stg:{stage}/{total}"),
                    if self.read_only {
                        "RGB: READ-ONLY".into()
                    } else {
                        if self.color_retry_after.is_some() {
                            "RGB: SYNC ERROR".into()
                        } else {
                            format!("RGB:#{:02x}{:02x}{:02x} SYNC", rgb[0], rgb[1], rgb[2])
                        }
                    },
                    (dpi as f32 / 6400.0 * 100.0).clamp(5.0, 100.0),
                )
            }
            Err(e) => (
                "G502 HERO: Disconnected".into(),
                format!("Read err: {e}"),
                "Retrying link...".into(),
                0.0,
            ),
        };
        if !send_ipc_request(&IpcRequest::UpdatePage {
            id: PAGE_ID.into(),
            title: None,
            line1: Some(line1.chars().take(26).collect()),
            line2: Some(line2.chars().take(26).collect()),
            line3: Some(line3.chars().take(16).collect()),
            bar: Some(bar),
        })
        .is_ok_and(|response| response.ok)
        {
            self.registered = false;
            self.deck_published_at = None;
        } else {
            self.deck_published_at = valid.then(Instant::now);
            self.deck_pending_marked = !valid;
        }
    }
}

fn key_matches_page(visible: bool, expected: usize, event: usize) -> bool {
    visible && expected == event
}

fn key_event() -> Option<(SystemTime, String, usize)> {
    let path = runtime_dir().ok()?.join("g510-key-event.json");
    let raw = fs::read(&path).ok()?;
    if raw.len() > 256 {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let key = value["key"].as_str()?;
    if value["ts"].as_i64().is_none() || !matches!(key, "L3" | "L4") {
        return None;
    }
    Some((
        fs::metadata(&path).ok()?.modified().ok()?,
        key.to_owned(),
        usize::try_from(value["page"].as_u64()?).ok()?,
    ))
}

fn serve_client(mut stream: UnixStream, owner: &mut Owner) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let mut line = String::new();
    BufReader::new(stream.try_clone()?)
        .take(512)
        .read_line(&mut line)?;
    let response = match serde_json::from_str::<Request>(&line) {
        Ok(request) => {
            let external_rgb = matches!(request, Request::SetRgb { .. });
            match owner.handle(request) {
                Ok(data) => {
                    if external_rgb {
                        owner.override_until = Some(Instant::now() + Duration::from_secs(2));
                    }
                    Response {
                        ok: true,
                        data: Some(data),
                        error: None,
                    }
                }
                Err(error) => Response {
                    ok: false,
                    data: None,
                    error: Some(error.to_string()),
                },
            }
        }
        Err(error) => Response {
            ok: false,
            data: None,
            error: Some(format!("invalid request: {error}")),
        },
    };
    serde_json::to_writer(&mut stream, &response)?;
    stream.write_all(b"\n")
}

fn run(read_only: bool) -> io::Result<()> {
    let dir = runtime_dir()?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join("g502d.lock"))?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::other("G502 owner already running"));
    }
    ownership_ready_via_systemctl()?;
    ownership_ready()?;
    let socket = dir.join("g502d.sock");
    if let Ok(meta) = fs::symlink_metadata(&socket) {
        if !meta.file_type().is_socket() || UnixStream::connect(&socket).is_ok() {
            return Err(io::Error::other("G502 owner socket is occupied or unsafe"));
        }
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    unsafe {
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
    }
    let mut owner = Owner::new(read_only);
    let mut next_tick = Instant::now();
    let mut ownership_error = None;
    while !SHUTDOWN.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Err(e) = serve_client(stream, &mut owner) {
                    eprintln!("[g502d] client: {e}");
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => eprintln!("[g502d] accept: {e}"),
        }
        if Instant::now() >= next_tick {
            if let Err(error) = ownership_ready() {
                if SHUTDOWN.load(Ordering::SeqCst) {
                    break;
                }
                eprintln!("[g502d] ownership lost; closing HID++ and exiting: {error}");
                owner.device = None;
                owner.deck_telemetry = None;
                owner.deck_caps = None;
                owner.deck_poll = None;
                ownership_error = Some(error);
                break;
            }
            if SHUTDOWN.load(Ordering::SeqCst) {
                break;
            }
            owner.deck();
            next_tick = Instant::now() + Duration::from_secs(1);
        }
        if !SHUTDOWN.load(Ordering::SeqCst) && owner.deck_poll.is_some() {
            owner.mark_refresh_if_due();
            if !SHUTDOWN.load(Ordering::SeqCst) {
                owner.deck_probe();
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if owner.registered {
        let _ = send_ipc_request(&IpcRequest::UnregisterPage { id: PAGE_ID.into() });
    }
    fs::remove_file(socket)?;
    match ownership_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let read_only = match args.as_slice() {
        [] => false,
        [mode] if mode == "--read-only" => true,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: g502d [--read-only]",
            ))
        }
    };
    run(read_only)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_parser_rejects_invalid_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rgb");
        fs::write(&path, "12 34 255\n").unwrap();
        assert_eq!(read_rgb(&path).unwrap(), [12, 34, 255]);
        for bad in ["256 0 0", "1 2", "1 2 3 4", "garbage"] {
            fs::write(&path, bad).unwrap();
            assert!(read_rgb(&path).is_err());
        }
    }
    #[test]
    fn lcd_stage_uses_sensor_dpi_not_stale_onboard_index() {
        assert_eq!(matching_stage(&[800, 1600, 2400, 0, 0], 2400), Some(3));
        assert_eq!(matching_stage(&[800, 1600, 2400, 0, 0], 2000), None);
        assert_eq!(matching_stage(&[800, 1600, 1600, 0, 0], 1600), None);
    }
    #[test]
    fn softkey_must_have_been_pressed_on_visible_g502_page() {
        assert!(key_matches_page(true, 7, 7));
        assert!(!key_matches_page(true, 7, 6));
        assert!(!key_matches_page(false, 7, 7));
    }
    #[test]
    fn one_stage_fallback_uses_supported_steps_without_flash() {
        let supported = SupportedDpi::Range {
            min: 100,
            max: 25_600,
            step: 50,
        };
        assert_eq!(next_standard_dpi(1600, &supported).unwrap(), 2400);
        assert_eq!(next_standard_dpi(6400, &supported).unwrap(), 400);
        assert_eq!(next_standard_dpi(1450, &supported).unwrap(), 1600);
        let limited = SupportedDpi::List(vec![800, 1600]);
        assert_eq!(next_standard_dpi(1600, &limited).unwrap(), 800);
        assert_eq!(next_standard_dpi(2000, &limited).unwrap(), 1600);
        assert!(next_standard_dpi(1600, &SupportedDpi::List(vec![150])).is_err());
    }
    #[test]
    fn read_only_mode_refuses_setters_before_opening_hidraw() {
        let mut owner = Owner::new(true);
        for req in [
            Request::SetRgb { rgb: [1, 2, 3] },
            Request::SetDpi { dpi: 1600 },
            Request::SetRate { interval_ms: 1 },
            Request::CycleDpi,
            Request::CycleProfile,
        ] {
            assert!(owner.handle(req).is_err());
            assert!(owner.device.is_none());
        }
    }
    #[test]
    fn unit_state_parser_fails_closed() {
        assert_eq!(
            parse_unit_states("ActiveState=inactive\nUnitFileState=masked\n").unwrap(),
            ("inactive", "masked")
        );
        for bad in [
            "",
            "ActiveState=inactive\n",
            "UnitFileState=masked\n",
            "ActiveState=inactive\nUnitFileState=\n",
            "ActiveState=inactive\nActiveState=active\nUnitFileState=masked\n",
        ] {
            assert!(parse_unit_states(bad).is_err());
        }
    }
    #[test]
    fn owner_gate_rejects_reactivation_and_unknown_state() {
        assert!(validate_ownership("inactive", "masked", "inactive", "masked").is_ok());
        for states in [
            ("active", "masked", "inactive", "masked"),
            ("inactive", "enabled", "inactive", "masked"),
            ("inactive", "masked", "active", "masked"),
            ("inactive", "masked", "inactive", "disabled"),
            ("failed", "masked", "inactive", "masked"),
        ] {
            assert!(validate_ownership(states.0, states.1, states.2, states.3).is_err());
        }
    }
    #[test]
    fn poll_gate_checks_each_step_before_any_device_io() {
        struct Fake {
            sent: std::rc::Rc<std::cell::Cell<usize>>,
        }
        impl ReportTransport for Fake {
            fn send(&mut self, _: &[u8]) -> io::Result<()> {
                self.sent.set(self.sent.get() + 1);
                Ok(())
            }
            fn receive(&mut self, _: Duration) -> io::Result<Option<Vec<u8>>> {
                Ok(Some(vec![0x10, 0xff, 0, 13, 9, 0, 0]))
            }
        }
        let sent = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut device = Device::new(Fake { sent: sent.clone() });
        let mut poll = DeckPoll::new(None, None);
        gated_deck_step(&mut poll, || Ok(()), || Ok(&mut device)).unwrap();
        assert_eq!(sent.get(), 1);
        let opened = std::cell::Cell::new(false);
        assert!(gated_deck_step(
            &mut poll,
            || Err(io::Error::other("owner reactivated")),
            || {
                opened.set(true);
                Ok(&mut device)
            }
        )
        .is_err());
        assert!(!opened.get(), "revoked owner must not reopen the device");
        assert_eq!(sent.get(), 1, "revoked owner must not issue the next query");
    }

    #[test]
    fn visible_lcd_marks_only_overdue_or_initial_refresh() {
        let fresh = Instant::now() - Duration::from_millis(900);
        let overdue = Instant::now() - Duration::from_secs(2);
        assert!(!refresh_marker_due(Some(fresh), false));
        assert!(refresh_marker_due(Some(overdue), false));
        assert!(refresh_marker_due(None, false));
        assert!(!refresh_marker_due(Some(overdue), true));
    }

    #[test]
    fn request_parser_is_closed_and_bounded() {
        assert!(matches!(
            serde_json::from_str::<Request>(r#"{"cmd":"status"}"#),
            Ok(Request::Status)
        ));
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"set_rgb","rgb":[1,2]}"#).is_err());
        assert!(
            serde_json::from_str::<Request>(r#"{"cmd":"set_dpi","dpi":1600,"persist":true}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"set_profile","page":1}"#).is_err());
        assert!(matches!(
            serde_json::from_str::<Request>(r#"{"cmd":"led_status"}"#),
            Ok(Request::LedStatus)
        ));
    }
}
