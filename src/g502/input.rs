//! Passive, read-only observation of G502 HERO pointer and keyboard evdev interfaces.
use std::collections::VecDeque;
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use evdev::{Device, EventType, InputEvent, KeyCode};

const USB_VENDOR: u16 = 0x046d;
const USB_PRODUCT: u16 = 0xc08b;
const KEY_F13: u16 = 183;
const BTN_FIRST: u16 = 0x100;
const BTN_LAST: u16 = 0x2e7;
const RETRY_DELAY: Duration = Duration::from_millis(500);

/// Match the keyboard endpoint, not the mouse button endpoint for the same USB device.
fn is_keyboard_identity(vendor: u16, product: u16, has_f13: bool, has_btn_left: bool) -> bool {
    vendor == USB_VENDOR && product == USB_PRODUCT && has_f13 && !has_btn_left
}

fn is_pointer_identity(vendor: u16, product: u16, has_btn_left: bool) -> bool {
    vendor == USB_VENDOR && product == USB_PRODUCT && has_btn_left
}

pub fn is_g502_pointer_device(device: &Device) -> bool {
    let id = device.input_id();
    device.supported_keys().is_some_and(|keys| {
        is_pointer_identity(id.vendor(), id.product(), keys.contains(KeyCode::BTN_LEFT))
    })
}

pub fn is_g502_keyboard_device(device: &Device) -> bool {
    let id = device.input_id();
    device.supported_keys().is_some_and(|keys| {
        is_keyboard_identity(
            id.vendor(),
            id.product(),
            keys.contains(KeyCode::new(KEY_F13)),
            keys.contains(KeyCode::BTN_LEFT),
        )
    })
}

/// Enumerate on each connection rather than retaining an event number across hotplug.
pub fn find_keyboard_device() -> io::Result<(PathBuf, Device)> {
    evdev::enumerate()
        .find(|(_, device)| is_g502_keyboard_device(device))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "G502 HERO F13 keyboard interface not found",
            )
        })
}

/// Discover the physical pointer interface independently from the F13 keyboard collection.
pub fn find_pointer_device() -> io::Result<(PathBuf, Device)> {
    evdev::enumerate()
        .find(|(_, device)| is_g502_pointer_device(device))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "G502 HERO pointer interface not found",
            )
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTransition {
    Press,
    Repeat,
    Release,
}

/// Ignore synchronization, other keys, and non-key events.
fn decode_event(event_type: EventType, code: u16, value: i32) -> Option<KeyTransition> {
    if event_type != EventType::KEY || code != KEY_F13 {
        return None;
    }
    match value {
        0 => Some(KeyTransition::Release),
        1 => Some(KeyTransition::Press),
        2 => Some(KeyTransition::Repeat),
        _ => None,
    }
}

/// Does not grab, inject, or bind input. `next_event` blocks until an F13 transition
/// or returns a read/discovery error; after an error the next call rediscovers the node.
pub struct PassiveInput {
    connected: Option<(PathBuf, Device)>,
    pending: VecDeque<KeyTransition>,
    retry_at: Instant,
}

impl PassiveInput {
    pub fn connect() -> io::Result<Self> {
        Ok(Self {
            connected: Some(find_keyboard_device()?),
            pending: VecDeque::new(),
            retry_at: Instant::now(),
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.connected.as_ref().map(|(path, _)| path.as_path())
    }

    pub fn next_event(&mut self) -> io::Result<KeyTransition> {
        loop {
            if let Some(transition) = self.pending.pop_front() {
                return Ok(transition);
            }
            if self.connected.is_none() {
                // A failed read or rediscovery cannot cause a tight enumeration loop.
                thread::sleep(self.retry_at.saturating_duration_since(Instant::now()));
                match find_keyboard_device() {
                    Ok(connected) => self.connected = Some(connected),
                    Err(error) => {
                        self.retry_at = Instant::now() + RETRY_DELAY;
                        return Err(error);
                    }
                }
            }
            let (_, device) = self.connected.as_mut().expect("connected above");
            let batch = device.fetch_events().map(|events| {
                let mut count = 0;
                let mut transitions = Vec::new();
                for event in events {
                    count += 1;
                    if let Some(transition) = decode_input_event(&event) {
                        transitions.push(transition);
                    }
                }
                (count, transitions)
            });
            match batch {
                Ok((count, transitions)) => {
                    self.pending.extend(transitions);
                    if count == 0 {
                        self.connected = None;
                        self.retry_at = Instant::now() + RETRY_DELAY;
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "G502 keyboard input closed",
                        ));
                    }
                }
                Err(error) => {
                    self.connected = None;
                    self.retry_at = Instant::now() + RETRY_DELAY;
                    return Err(error);
                }
            }
        }
    }
}

fn decode_input_event(event: &InputEvent) -> Option<KeyTransition> {
    decode_event(event.event_type(), event.code(), event.value())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonObservation {
    Pointer {
        code: KeyCode,
        transition: KeyTransition,
    },
    KeyboardF13(KeyTransition),
}

fn decode_button_event(
    event_type: EventType,
    code: u16,
    value: i32,
    pointer: bool,
) -> Option<ButtonObservation> {
    if pointer {
        if event_type != EventType::KEY || !(BTN_FIRST..=BTN_LAST).contains(&code) {
            return None;
        }
        let transition = match value {
            0 => KeyTransition::Release,
            1 => KeyTransition::Press,
            _ => return None,
        };
        Some(ButtonObservation::Pointer {
            code: KeyCode::new(code),
            transition,
        })
    } else {
        decode_event(event_type, code, value).map(ButtonObservation::KeyboardF13)
    }
}

/// Wait at most `timeout` for one physical BTN press/release or keyboard F13 transition.
/// Missing/disconnected nodes are rediscovered independently, without grabbing input.
pub fn observe_buttons(timeout: Duration) -> io::Result<Option<ButtonObservation>> {
    let deadline = Instant::now() + timeout;
    let mut pointer: Option<(PathBuf, Device)> = None;
    let mut keyboard: Option<(PathBuf, Device)> = None;
    let mut pointer_retry_at = Instant::now();
    let mut keyboard_retry_at = Instant::now();
    loop {
        if pointer.is_none() && Instant::now() >= pointer_retry_at {
            pointer = find_pointer_device().ok();
            pointer_retry_at = Instant::now() + RETRY_DELAY;
        }
        if keyboard.is_none() && Instant::now() >= keyboard_retry_at {
            keyboard = find_keyboard_device().ok();
            keyboard_retry_at = Instant::now() + RETRY_DELAY;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        let mut fds = Vec::with_capacity(2);
        if let Some((_, device)) = pointer.as_ref() {
            fds.push(libc::pollfd {
                fd: device.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let has_pointer = !fds.is_empty();
        if let Some((_, device)) = keyboard.as_ref() {
            fds.push(libc::pollfd {
                fd: device.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let wait = remaining.min(RETRY_DELAY).as_millis().max(1) as i32;
        // SAFETY: poll only borrows the initialized descriptors for the duration of this call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, wait) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
            continue;
        }
        for (index, fd) in fds.iter().enumerate() {
            if fd.revents == 0 {
                continue;
            }
            let endpoint = if has_pointer && index == 0 {
                &mut pointer
            } else {
                &mut keyboard
            };
            if fd.revents & libc::POLLIN == 0 {
                *endpoint = None;
                continue;
            }
            let is_pointer = has_pointer && index == 0;
            let batch = endpoint
                .as_mut()
                .expect("polled endpoint")
                .1
                .fetch_events()
                .map(|events| {
                    let mut count = 0;
                    let mut first = None;
                    for event in events {
                        count += 1;
                        if first.is_none() {
                            first = decode_button_event(
                                event.event_type(),
                                event.code(),
                                event.value(),
                                is_pointer,
                            );
                        }
                    }
                    (count, first)
                });
            match batch {
                Ok((count, first)) => {
                    if count == 0 {
                        *endpoint = None;
                    }
                    if first.is_some() {
                        return Ok(first);
                    }
                }
                Err(_) => *endpoint = None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_f13_keyboard_endpoint() {
        assert!(is_keyboard_identity(0x046d, 0xc08b, true, false));
        assert!(!is_keyboard_identity(0x046d, 0xc08b, true, true));
        assert!(!is_keyboard_identity(0x046d, 0xc08b, false, false));
        assert!(!is_keyboard_identity(0x046d, 0xc22d, true, false));
        assert!(!is_keyboard_identity(0x1234, 0xc08b, true, false));
    }

    #[test]
    fn matches_pointer_independently_of_f13() {
        assert!(is_pointer_identity(0x046d, 0xc08b, true));
        assert!(!is_pointer_identity(0x046d, 0xc08b, false));
        assert!(!is_pointer_identity(0x046d, 0xc22d, true));
        assert!(!is_pointer_identity(0x1234, 0xc08b, true));
    }

    #[test]
    fn decodes_pointer_buttons_separately_from_keyboard_f13() {
        for (value, expected) in [
            (0, Some(KeyTransition::Release)),
            (1, Some(KeyTransition::Press)),
            (2, None),
            (3, None),
        ] {
            assert_eq!(
                decode_button_event(EventType::KEY, KeyCode::BTN_SIDE.0, value, true),
                expected.map(|transition| ButtonObservation::Pointer {
                    code: KeyCode::BTN_SIDE,
                    transition
                })
            );
        }
        assert_eq!(decode_button_event(EventType::KEY, KEY_F13, 1, true), None);
        assert_eq!(
            decode_button_event(EventType::KEY, KeyCode::BTN_LEFT.0, 1, false),
            None
        );
        assert_eq!(
            decode_button_event(EventType::KEY, KEY_F13, 1, false),
            Some(ButtonObservation::KeyboardF13(KeyTransition::Press))
        );
        assert_eq!(
            decode_button_event(EventType::SYNCHRONIZATION, KeyCode::BTN_SIDE.0, 1, true),
            None
        );
    }

    #[test]
    fn decodes_only_f13_transitions() {
        for (value, expected) in [
            (0, Some(KeyTransition::Release)),
            (1, Some(KeyTransition::Press)),
            (2, Some(KeyTransition::Repeat)),
            (3, None),
        ] {
            let event = InputEvent::new(EventType::KEY.0, KEY_F13, value);
            assert_eq!(decode_input_event(&event), expected);
        }
        assert_eq!(decode_event(EventType::KEY, 184, 1), None);
        assert_eq!(decode_event(EventType::SYNCHRONIZATION, KEY_F13, 1), None);
    }
}
