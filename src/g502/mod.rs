//! HID++ 2.0 discovery for the wired G502 HERO (046d:c08b).
//! Calls are serialized on one transport; protocol queries do not change device settings.
pub mod features;
pub mod input;
pub mod r#macro;
pub mod profile;
pub mod runtime;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DEVICE_INDEX: u8 = 0xff;
const TIMEOUT: Duration = Duration::from_millis(350);
// shortcut: 1024 unrelated reports per query; increase if a future device emits >2.9 kHz.
const MAX_IGNORED: usize = 1024;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Timeout,
    Protocol(&'static str),
    Device(u8),
    Context(&'static str, Box<Error>),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Timeout => write!(f, "HID++ response timed out"),
            Self::Protocol(message) => write!(f, "invalid HID++ response: {message}"),
            Self::Device(code) => write!(f, "HID++ device error 0x{code:02x}"),
            Self::Context(operation, error) => write!(f, "{operation}: {error}"),
        }
    }
}

impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A single report at a time; implementations must return complete HID reports, not byte streams.
/// `None` means the deadline elapsed without a report.
pub trait ReportTransport {
    fn send(&mut self, report: &[u8]) -> io::Result<()>;
    fn receive(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
}

pub struct HidrawTransport(File);

impl HidrawTransport {
    pub fn open(path: &Path) -> io::Result<Self> {
        // HID++ protocol queries require OUTPUT reports, so the descriptor is O_RDWR.
        Ok(Self(
            OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)?,
        ))
    }
}

impl ReportTransport for HidrawTransport {
    fn send(&mut self, report: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.0.write(report) {
                Ok(count) if count == report.len() => return Ok(()),
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "partial HID report",
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    let mut fd = libc::pollfd {
                        fd: self.0.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let ms = remaining
                        .as_millis()
                        .saturating_add(1)
                        .min(i32::MAX as u128) as i32;
                    // SAFETY: fd points to one initialized pollfd, and poll does not retain its pointer.
                    let ready = unsafe { libc::poll(&mut fd, 1, ms) };
                    if ready == 0 {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    if ready < 0 {
                        let error = io::Error::last_os_error();
                        if error.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(error);
                    }
                    if fd.revents & libc::POLLOUT == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "hidraw disconnected",
                        ));
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn receive(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            let mut fd = libc::pollfd {
                fd: self.0.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // poll rounds down to milliseconds; round up to avoid spinning on sub-ms remainder.
            let ms = remaining
                .as_millis()
                .saturating_add(1)
                .min(i32::MAX as u128) as i32;
            // SAFETY: fd points to one initialized pollfd, and poll does not retain its pointer.
            let ready = unsafe { libc::poll(&mut fd, 1, ms) };
            if ready == 0 {
                return Ok(None);
            }
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if fd.revents & libc::POLLIN == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "hidraw disconnected",
                ));
            }
            let mut buffer = [0; 20];
            match self.0.read(&mut buffer) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "hidraw closed",
                    ))
                }
                Ok(count) => return Ok(Some(buffer[..count].to_vec())),
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::Interrupted =>
                {
                    continue
                }
                Err(error) => return Err(error),
            }
        }
    }
}

/// Select only the vendor-specific HID collection under USB interface 1; the boot mouse
/// on interface 0 must not be used as a configuration endpoint.
pub fn find_device() -> io::Result<PathBuf> {
    find_device_in(Path::new("/sys/class/hidraw"), Path::new("/dev"))
}

fn find_device_in(sysfs: &Path, dev: &Path) -> io::Result<PathBuf> {
    let mut entries: Vec<_> = fs::read_dir(sysfs)?.collect::<io::Result<_>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("hidraw") {
            continue;
        }
        let device = entry.path().join("device");
        let Ok(target) = fs::canonicalize(&device) else {
            continue;
        };
        if !target
            .components()
            .any(|component| component.as_os_str().to_string_lossy().ends_with(":1.1"))
        {
            continue;
        }
        let Ok(uevent) = fs::read_to_string(device.join("uevent")) else {
            continue;
        };
        let Some(id) = uevent.lines().find_map(|line| line.strip_prefix("HID_ID=")) else {
            continue;
        };
        let mut parts = id.split(':');
        let identity = (parts.next(), parts.next(), parts.next(), parts.next());
        if !matches!(identity, (Some("0003"), Some(vendor), Some(product), None)
            if u32::from_str_radix(vendor, 16) == Ok(0x046d)
            && u32::from_str_radix(product, 16) == Ok(0xc08b))
        {
            continue;
        }
        let path = dev.join(name);
        if path.exists() {
            return Ok(path);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "G502 HERO HID++ interface 1 not found",
    ))
}

pub struct Device<T: ReportTransport> {
    transport: T,
    next_software_id: u8,
}

impl<T: ReportTransport> Device<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            next_software_id: 0x0d,
        }
    }

    /// Sends a short query. Accepts either short or long replies, and rejects stale replies
    /// (including those from another software ID) while respecting a single deadline.
    pub fn query(&mut self, index: u8, function: u8, params: &[u8]) -> Result<Vec<u8>, Error> {
        self.query_report(index, function, params, 0x10)
    }

    /// Sends a 20-byte HID++ query with up to 16 parameter bytes.
    pub fn query_long(&mut self, index: u8, function: u8, params: &[u8]) -> Result<Vec<u8>, Error> {
        self.query_report(index, function, params, 0x11)
    }

    fn query_report(
        &mut self,
        index: u8,
        function: u8,
        params: &[u8],
        report_id: u8,
    ) -> Result<Vec<u8>, Error> {
        let max_params = if report_id == 0x10 { 3 } else { 16 };
        if function > 15 || params.len() > max_params {
            return Err(Error::Protocol(if report_id == 0x10 {
                "short query function or parameter length"
            } else {
                "long query function or parameter length"
            }));
        }
        let command = (function << 4) | self.next_software_id;
        self.next_software_id = self.next_software_id % 15 + 1;
        let mut request = vec![0; 4 + max_params];
        request[..4].copy_from_slice(&[report_id, DEVICE_INDEX, index, command]);
        request[4..4 + params.len()].copy_from_slice(params);
        self.transport.send(&request)?;
        let deadline = Instant::now() + TIMEOUT;
        for _ in 0..MAX_IGNORED {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::Timeout);
            }
            let response = match self.transport.receive(remaining) {
                Ok(Some(report)) => report,
                Ok(None) => return Err(Error::Timeout),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(Error::Io(error)),
            };
            if response.len() < 4
                || !matches!(response[0], 0x10 | 0x11)
                || response[1] != DEVICE_INDEX
            {
                continue;
            }
            let matches_request = (response[2] == index && response[3] == command)
                || (response.len() >= 5
                    && (response[2] == 0xff || response[2] == 0x8f)
                    && response[3] == index
                    && response[4] == command);
            if response.len() != if response[0] == 0x10 { 7 } else { 20 } {
                if matches_request {
                    return Err(Error::Protocol("report size"));
                }
                continue;
            }
            // HID++ 2.0 errors arrive as 0x11 ff ff <index> <function+sid> <code>.
            if response[0] == 0x11
                && response[2] == 0xff
                && response[3] == index
                && response[4] == command
            {
                return Err(Error::Device(response[5]));
            }
            // HID++ 1.0 error framing can also be returned for unsupported requests.
            if response[0] == 0x10
                && response[2] == 0x8f
                && response[3] == index
                && response[4] == command
            {
                return Err(Error::Device(response[5]));
            }
            if response[2] == index && response[3] == command {
                return Ok(response[4..].to_vec());
            }
        }
        Err(Error::Timeout)
    }

    pub fn protocol_version(&mut self) -> Result<(u8, u8), Error> {
        let reply = self.query(0, 1, &[0, 0, 0x42])?;
        if reply.len() < 3 || reply[2] != 0x42 {
            return Err(Error::Protocol("root ping/version echo"));
        }
        Ok((reply[0], reply[1]))
    }

    pub fn feature_index(&mut self, feature_id: u16) -> Result<Option<u8>, Error> {
        let reply = self.query(0, 0, &feature_id.to_be_bytes())?;
        let index = *reply
            .first()
            .ok_or(Error::Protocol("root GetFeature payload"))?;
        Ok((index != 0).then_some(index))
    }

    /// Enumerate the advertised feature set, with root lookup fallback for devices without it.
    /// Entries are (feature ID, runtime index), in index order when enumeration is supported.
    pub fn features(&mut self) -> Result<Vec<(u16, u8)>, Error> {
        let mut features = vec![(0x0000, 0)];
        if let Some(set_index) = self.feature_index(0x0001)? {
            let count = *self
                .query(set_index, 0, &[])?
                .first()
                .ok_or(Error::Protocol("Feature Set count"))?;
            // shortcut: at most 128 features in a probe; raise only for a verified larger device.
            if count > 128 {
                return Err(Error::Protocol("Feature Set count exceeds 128"));
            }
            for index in 1..=count {
                let reply = self.query(set_index, 1, &[index])?;
                if reply.len() < 2 {
                    return Err(Error::Protocol("Feature Set ID"));
                }
                features.push((u16::from_be_bytes([reply[0], reply[1]]), index));
            }
        } else {
            for &id in PROBE_FEATURES {
                if let Some(index) = self.feature_index(id)? {
                    features.push((id, index));
                }
            }
        }
        Ok(features)
    }
}

/// Fallback query-only IDs for devices not advertising Feature Set.
pub const PROBE_FEATURES: &[u16] = &[
    0x0001, 0x0003, 0x0005, 0x1300, 0x2201, 0x8060, 0x8070, 0x8100, 0x8110,
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::os::unix::fs::symlink;

    struct Fake {
        sent: Vec<Vec<u8>>,
        replies: VecDeque<io::Result<Option<Vec<u8>>>>,
    }
    impl Fake {
        fn new(replies: Vec<Option<Vec<u8>>>) -> Self {
            Self {
                sent: Vec::new(),
                replies: replies.into_iter().map(Ok).collect(),
            }
        }
        fn disconnected() -> Self {
            Self {
                sent: Vec::new(),
                replies: VecDeque::from([Err(io::ErrorKind::BrokenPipe.into())]),
            }
        }
    }
    impl ReportTransport for Fake {
        fn send(&mut self, report: &[u8]) -> io::Result<()> {
            self.sent.push(report.to_vec());
            Ok(())
        }
        fn receive(&mut self, _: Duration) -> io::Result<Option<Vec<u8>>> {
            self.replies.pop_front().unwrap_or(Ok(None))
        }
    }

    #[test]
    fn ping_accepts_long_reply_to_short_request() {
        let mut device = Device::new(Fake::new(vec![Some(vec![
            0x11, 0xff, 0, 0x1d, 4, 2, 0x42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ])]));
        assert_eq!(device.protocol_version().unwrap(), (4, 2));
        assert_eq!(device.transport.sent[0], [0x10, 0xff, 0, 0x1d, 0, 0, 0x42]);
    }

    #[test]
    fn get_feature_skips_other_software_id_and_matches_short_reply() {
        let mut device = Device::new(Fake::new(vec![
            Some(vec![0x10, 0xff, 0, 0x0e, 99, 0, 0]),
            Some(vec![0x10, 0xff, 0, 0x0d, 0x0c, 0, 0]),
        ]));
        assert_eq!(device.feature_index(0x8100).unwrap(), Some(0x0c));
        assert_eq!(
            device.transport.sent[0],
            [0x10, 0xff, 0, 0x0d, 0x81, 0x00, 0]
        );
    }

    #[test]
    fn mismatched_error_is_ignored_and_matched_error_is_reported() {
        let mut device = Device::new(Fake::new(vec![
            Some(vec![
                0x11, 0xff, 0xff, 0, 0x0e, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ]),
            Some(vec![
                0x11, 0xff, 0xff, 0, 0x0d, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ]),
        ]));
        assert!(matches!(
            device.feature_index(0x8110),
            Err(Error::Device(7))
        ));
    }

    #[test]
    fn timeout_and_invalid_payload() {
        let mut device = Device::new(Fake::new(vec![
            Some(vec![0x10, 0xff, 0, 0x0e, 0, 0, 0]),
            None,
        ]));
        assert!(matches!(device.feature_index(0x8110), Err(Error::Timeout)));
        let mut device = Device::new(Fake::new(vec![Some(vec![0x10, 0xff, 0, 0x0d, 0, 0, 0])]));
        assert_eq!(device.feature_index(0x8110).unwrap(), None);
        assert!(matches!(device.query(0, 16, &[]), Err(Error::Protocol(_))));
    }

    #[test]
    fn serial_requests_match_long_feature_reply_and_legacy_error() {
        let mut feature_reply = vec![0; 20];
        feature_reply[..5].copy_from_slice(&[0x11, 0xff, 0, 0x0e, 0x0d]);
        let mut device = Device::new(Fake::new(vec![
            Some(vec![0x10, 0xff, 0, 0x0d, 0x0c, 0, 0]),
            Some(vec![0x10, 0xff, 0, 0x0d, 0x01, 0, 0]), // stale first reply
            Some(feature_reply),
            Some(vec![0x10, 0xff, 0x8f, 0, 0x0f, 0x09, 0]),
        ]));
        assert_eq!(device.feature_index(0x8100).unwrap(), Some(0x0c));
        assert_eq!(device.feature_index(0x8110).unwrap(), Some(0x0d));
        assert!(matches!(
            device.feature_index(0x8070),
            Err(Error::Device(9))
        ));
        assert_eq!(
            device
                .transport
                .sent
                .iter()
                .map(|r| r[3])
                .collect::<Vec<_>>(),
            [0x0d, 0x0e, 0x0f]
        );
    }

    #[test]
    fn malformed_matching_report_is_not_accepted() {
        let mut device = Device::new(Fake::new(vec![Some(vec![0x11, 0xff, 0, 0x0d, 0x0c, 0, 0])]));
        assert!(matches!(
            device.feature_index(0x8100),
            Err(Error::Protocol("report size"))
        ));
        let mut device = Device::new(Fake::new(vec![Some(vec![0x10, 0xff, 0, 0x0d])]));
        assert!(matches!(
            device.feature_index(0x8100),
            Err(Error::Protocol("report size"))
        ));
    }

    #[test]
    fn long_query_frames_and_matches_full_payload() {
        let params: Vec<u8> = (0..16).collect();
        let mut reply = vec![0; 20];
        reply[..4].copy_from_slice(&[0x11, 0xff, 0x81, 0x2d]);
        reply[4..].copy_from_slice(&params);
        let mut device = Device::new(Fake::new(vec![Some(reply)]));
        assert_eq!(device.query_long(0x81, 2, &params).unwrap(), params);
        assert_eq!(
            device.transport.sent[0],
            [&[0x11, 0xff, 0x81, 0x2d][..], &params].concat()
        );

        let mut device = Device::new(Fake::new(vec![Some(vec![0x10, 0xff, 0x81, 0x0d, 9, 8, 7])]));
        assert_eq!(device.query_long(0x81, 0, &[0x42]).unwrap(), [9, 8, 7]);
        assert_eq!(
            device.transport.sent[0],
            [&[0x11, 0xff, 0x81, 0x0d, 0x42][..], &[0; 15]].concat()
        );
    }

    #[test]
    fn long_query_ignores_unrelated_reports_and_wrong_software_id() {
        let mut matched = vec![0; 20];
        matched[..5].copy_from_slice(&[0x11, 0xff, 0x81, 0x2d, 0x42]);
        let mut wrong_id = matched.clone();
        wrong_id[3] = 0x2e;
        let mut wrong_index = matched.clone();
        wrong_index[2] = 0x82;
        let mut device = Device::new(Fake::new(vec![
            Some(wrong_id),
            Some(wrong_index),
            Some(vec![0x11, 0xff, 0x82, 0x2d, 0]),
            Some(vec![0x12, 0xff, 0x81, 0x2d, 0]),
            Some(matched),
        ]));
        let reply = device.query_long(0x81, 2, &[]).unwrap();
        assert_eq!(reply.len(), 16);
        assert_eq!(reply[0], 0x42);
    }

    #[test]
    fn long_query_matches_both_error_frames_and_rejects_malformed_match() {
        let mut device = Device::new(Fake::new(vec![
            Some(vec![0x10, 0xff, 0x8f, 0x81, 0x2e, 3, 0]),
            Some(vec![0x10, 0xff, 0x8f, 0x81, 0x2d, 7, 0]),
        ]));
        assert!(matches!(
            device.query_long(0x81, 2, &[]),
            Err(Error::Device(7))
        ));
        let mut error = vec![0; 20];
        error[..6].copy_from_slice(&[0x11, 0xff, 0xff, 0x81, 0x2d, 9]);
        let mut device = Device::new(Fake::new(vec![Some(error)]));
        assert!(matches!(
            device.query_long(0x81, 2, &[]),
            Err(Error::Device(9))
        ));
        let mut device = Device::new(Fake::new(vec![Some(vec![0x11, 0xff, 0x81, 0x2d, 0])]));
        assert!(matches!(
            device.query_long(0x81, 2, &[]),
            Err(Error::Protocol("report size"))
        ));
    }

    #[test]
    fn long_query_rejects_invalid_input_timeout_and_disconnect() {
        let mut device = Device::new(Fake::new(vec![None]));
        assert!(matches!(
            device.query_long(0, 16, &[]),
            Err(Error::Protocol(_))
        ));
        assert!(matches!(
            device.query_long(0, 0, &[0; 17]),
            Err(Error::Protocol(_))
        ));
        assert!(device.transport.sent.is_empty());
        assert!(matches!(device.query_long(0, 0, &[]), Err(Error::Timeout)));
        assert_eq!(device.transport.sent[0][3], 0x0d);
        let mut device = Device::new(Fake::disconnected());
        assert!(
            matches!(device.query_long(0, 0, &[]), Err(Error::Io(error)) if error.kind() == io::ErrorKind::BrokenPipe)
        );
    }

    #[test]
    fn enumerates_feature_set_in_index_order() {
        let mut device = Device::new(Fake::new(vec![
            Some(vec![0x10, 0xff, 0, 0x0d, 1, 0, 0]), // root GetFeature(0x0001)
            Some(vec![0x10, 0xff, 1, 0x0e, 2, 0, 0]), // GetCount
            Some(vec![0x10, 0xff, 1, 0x1f, 0, 1, 0]), // index 1: Feature Set
            Some(vec![0x10, 0xff, 1, 0x11, 0x81, 0, 0]), // index 2: profiles
        ]));
        assert_eq!(device.features().unwrap(), [(0, 0), (1, 1), (0x8100, 2)]);
        assert_eq!(device.transport.sent[2], [0x10, 0xff, 1, 0x1f, 1, 0, 0]);
        assert_eq!(device.transport.sent[3], [0x10, 0xff, 1, 0x11, 2, 0, 0]);
    }

    #[test]
    fn skips_wrong_interface_and_identity() {
        let root = tempfile::tempdir().unwrap();
        let sys = root.path().join("sys");
        let dev = root.path().join("dev");
        fs::create_dir_all(&sys).unwrap();
        fs::create_dir_all(&dev).unwrap();
        for (name, interface, id) in [
            ("hidraw0", "1-2:1.0", "0003:0000046D:0000C08B"),
            ("hidraw1", "1-2:1.1", "0003:0000046D:0000C08A"),
            ("hidraw2", "1-2:1.1", "0003:0000046D:0000C08B"),
        ] {
            let target = root
                .path()
                .join(interface)
                .join(format!("0003:046D:C08B.{name}"));
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("uevent"), format!("HID_ID={id}\n")).unwrap();
            fs::create_dir_all(sys.join(name)).unwrap();
            symlink(&target, sys.join(name).join("device")).unwrap();
            fs::write(dev.join(name), "").unwrap();
        }
        assert_eq!(find_device_in(&sys, &dev).unwrap(), dev.join("hidraw2"));
    }
}
