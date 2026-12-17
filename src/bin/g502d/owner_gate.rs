//! Fresh systemd state reads over persistent bus connections, before each HID++ operation.
use std::cell::RefCell;
use std::ffi::{c_char, c_int, CStr, CString};
use std::io;
use std::ptr;

#[repr(C)]
struct SdBus {
    _private: [u8; 0],
}
#[repr(C)]
struct SdBusMessage {
    _private: [u8; 0],
}

#[repr(C)]
struct SdBusError {
    name: *const c_char,
    message: *const c_char,
    need_free: c_int,
}

#[link(name = "systemd")]
unsafe extern "C" {
    fn sd_bus_error_free(error: *mut SdBusError) -> *mut SdBusError;
    fn sd_bus_open_system(ret: *mut *mut SdBus) -> c_int;
    fn sd_bus_new(ret: *mut *mut SdBus) -> c_int;
    fn sd_bus_set_address(bus: *mut SdBus, address: *const c_char) -> c_int;
    fn sd_bus_set_bus_client(bus: *mut SdBus, client: c_int) -> c_int;
    fn sd_bus_start(bus: *mut SdBus) -> c_int;
    fn sd_bus_set_method_call_timeout(bus: *mut SdBus, usec: u64) -> c_int;
    fn sd_bus_unref(bus: *mut SdBus) -> *mut SdBus;
    fn sd_bus_message_unref(message: *mut SdBusMessage) -> *mut SdBusMessage;
    fn sd_bus_call_method(
        bus: *mut SdBus,
        destination: *const c_char,
        path: *const c_char,
        interface: *const c_char,
        member: *const c_char,
        error: *mut SdBusError,
        reply: *mut *mut SdBusMessage,
        types: *const c_char,
        ...
    ) -> c_int;
    fn sd_bus_message_read(message: *mut SdBusMessage, types: *const c_char, ...) -> c_int;
    fn sd_bus_get_property_string(
        bus: *mut SdBus,
        destination: *const c_char,
        path: *const c_char,
        interface: *const c_char,
        member: *const c_char,
        error: *mut SdBusError,
        value: *mut *mut c_char,
    ) -> c_int;
}

fn checked(result: c_int, operation: &str) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::other(format!(
            "{operation}: {}",
            io::Error::from_raw_os_error(-result)
        )))
    } else {
        Ok(())
    }
}

fn unloaded_is_safe(error: &CStr, file: &str) -> bool {
    file == "masked" && error == c"org.freedesktop.systemd1.NoSuchUnit"
}

struct Bus(*mut SdBus);
impl Drop for Bus {
    fn drop(&mut self) {
        unsafe { sd_bus_unref(self.0) };
    }
}

struct Reply(*mut SdBusMessage);
impl Drop for Reply {
    fn drop(&mut self) {
        unsafe { sd_bus_message_unref(self.0) };
    }
}

impl Bus {
    fn system() -> io::Result<Self> {
        let mut ptr = ptr::null_mut();
        checked(
            unsafe { sd_bus_open_system(&mut ptr) },
            "open system manager bus",
        )?;
        if ptr.is_null() {
            return Err(io::Error::other(
                "system manager bus returned no connection",
            ));
        }
        let bus = Self(ptr);
        bus.timeout()?;
        Ok(bus)
    }

    fn user() -> io::Result<Self> {
        // The user manager exposes its systemd peer API on the private socket, not the session bus.
        let directory = super::runtime_dir()?;
        let address = CString::new(format!("unix:path={}/systemd/private", directory.display()))
            .map_err(|_| io::Error::other("invalid user manager bus address"))?;
        Self::user_at(&address)
    }

    fn user_at(address: &CStr) -> io::Result<Self> {
        let mut ptr = ptr::null_mut();
        checked(unsafe { sd_bus_new(&mut ptr) }, "allocate user manager bus")?;
        if ptr.is_null() {
            return Err(io::Error::other("user manager bus returned no connection"));
        }
        let bus = Self(ptr);
        checked(
            unsafe { sd_bus_set_address(bus.0, address.as_ptr()) },
            "set user manager address",
        )?;
        checked(
            unsafe { sd_bus_set_bus_client(bus.0, 0) },
            "configure user manager peer",
        )?;
        checked(unsafe { sd_bus_start(bus.0) }, "connect user manager bus")?;
        bus.timeout()?;
        Ok(bus)
    }

    fn timeout(&self) -> io::Result<()> {
        checked(
            unsafe { sd_bus_set_method_call_timeout(self.0, 500_000) },
            "bound systemd state request",
        )
    }

    fn property(&self, path: &CStr, property: &CStr) -> io::Result<String> {
        let mut value = ptr::null_mut();
        let result = unsafe {
            sd_bus_get_property_string(
                self.0,
                c"org.freedesktop.systemd1".as_ptr(),
                path.as_ptr(),
                c"org.freedesktop.systemd1.Unit".as_ptr(),
                property.as_ptr(),
                ptr::null_mut(),
                &mut value,
            )
        };
        let text = if result >= 0 && !value.is_null() {
            unsafe { CStr::from_ptr(value) }
                .to_str()
                .map(str::to_owned)
                .map_err(|_| io::Error::other("invalid systemd state encoding"))
        } else if result < 0 {
            checked(result, "read systemd unit state").map(|()| String::new())
        } else {
            Err(io::Error::other("systemd returned no unit state"))
        };
        unsafe { libc::free(value.cast()) };
        text
    }

    fn unit_states(&self, name: &CStr) -> io::Result<(String, String)> {
        let mut file_message = ptr::null_mut();
        let result = unsafe {
            sd_bus_call_method(
                self.0,
                c"org.freedesktop.systemd1".as_ptr(),
                c"/org/freedesktop/systemd1".as_ptr(),
                c"org.freedesktop.systemd1.Manager".as_ptr(),
                c"GetUnitFileState".as_ptr(),
                ptr::null_mut(),
                &mut file_message,
                c"s".as_ptr(),
                name.as_ptr(),
            )
        };
        if result < 0 {
            unsafe { sd_bus_message_unref(file_message) };
            checked(result, "read systemd unit-file state")?;
        }
        if file_message.is_null() {
            return Err(io::Error::other("systemd returned no unit-file state"));
        }
        let file_message = Reply(file_message);
        let mut file: *const c_char = ptr::null();
        let read = unsafe { sd_bus_message_read(file_message.0, c"s".as_ptr(), &mut file) };
        checked(read, "decode unit-file state")?;
        if read == 0 || file.is_null() {
            return Err(io::Error::other(
                "systemd returned malformed unit-file state",
            ));
        }
        let file = unsafe { CStr::from_ptr(file) }
            .to_str()
            .map(str::to_owned)
            .map_err(|_| io::Error::other("invalid unit-file state"))?;

        let mut message = ptr::null_mut();
        let mut error = SdBusError {
            name: ptr::null(),
            message: ptr::null(),
            need_free: 0,
        };
        let result = unsafe {
            sd_bus_call_method(
                self.0,
                c"org.freedesktop.systemd1".as_ptr(),
                c"/org/freedesktop/systemd1".as_ptr(),
                c"org.freedesktop.systemd1.Manager".as_ptr(),
                c"GetUnit".as_ptr(),
                &mut error,
                &mut message,
                c"s".as_ptr(),
                name.as_ptr(),
            )
        };
        let missing = result < 0
            && !error.name.is_null()
            && unloaded_is_safe(unsafe { CStr::from_ptr(error.name) }, &file);
        unsafe { sd_bus_error_free(&mut error) };
        if result < 0 {
            unsafe { sd_bus_message_unref(message) };
            if missing {
                return Ok(("inactive".into(), file));
            }
            checked(result, "read loaded systemd unit")?;
        }
        if message.is_null() {
            return Err(io::Error::other("systemd returned no unit object"));
        }
        let message = Reply(message);
        let mut path: *const c_char = ptr::null();
        let read = unsafe { sd_bus_message_read(message.0, c"o".as_ptr(), &mut path) };
        checked(read, "read unit path")?;
        if read == 0 || path.is_null() {
            return Err(io::Error::other("systemd returned no unit path"));
        }
        let active = self.property(unsafe { CStr::from_ptr(path) }, c"ActiveState")?;
        Ok((active, file))
    }
}

struct Gate {
    system: Bus,
    user: Bus,
}
impl Gate {
    fn new() -> io::Result<Self> {
        Ok(Self {
            system: Bus::system()?,
            user: Bus::user()?,
        })
    }

    fn states(&self) -> io::Result<((String, String), (String, String))> {
        Ok((
            self.system.unit_states(c"ratbagd.service")?,
            self.user.unit_states(c"g510-g502-deck.service")?,
        ))
    }
}

thread_local! {
    static GATE: RefCell<Option<Gate>> = const { RefCell::new(None) };
}

pub(super) fn states() -> io::Result<((String, String), (String, String))> {
    GATE.with(|cell| {
        let mut slot = cell
            .try_borrow_mut()
            .map_err(|_| io::Error::other("recursive ownership gate"))?;
        if slot.is_none() {
            *slot = Some(Gate::new()?);
        }
        slot.as_ref().expect("initialized ownership gate").states()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_missing_masked_unit_is_safe() {
        assert!(unloaded_is_safe(
            c"org.freedesktop.systemd1.NoSuchUnit",
            "masked"
        ));
        assert!(!unloaded_is_safe(
            c"org.freedesktop.systemd1.NoSuchUnit",
            "enabled"
        ));
        assert!(!unloaded_is_safe(
            c"org.freedesktop.DBus.Error.NoReply",
            "masked"
        ));
        assert!(!unloaded_is_safe(
            c"org.freedesktop.systemd1.NoSuchUnit",
            "masked-runtime"
        ));
    }

    #[test]
    fn missing_private_bus_fails_closed() {
        let error = Bus::user_at(c"unix:path=/run/user/0/systemd/g502d-nonexistent-private")
            .err()
            .expect("missing manager bus must be rejected");
        assert!(error.to_string().contains("connect user manager bus"));
    }

    #[test]
    #[ignore = "requires both live systemd managers; no HID++ access"]
    fn persistent_bus_latency() {
        let gate = Gate::new().unwrap();
        let start = std::time::Instant::now();
        for _ in 0..30 {
            let _ = gate.states().unwrap();
        }
        eprintln!(
            "30 fresh systemd state pairs: {:.3} ms",
            start.elapsed().as_secs_f64() * 1e3
        );
    }

    #[test]
    #[ignore = "requires both live systemd managers; no HID++ access"]
    fn persistent_bus_states_match_systemctl() {
        let ((ratbag, masked), (deck, deck_masked)) = Gate::new().unwrap().states().unwrap();
        assert_eq!(
            (ratbag, masked),
            super::super::unit_states("ratbagd.service", false).unwrap()
        );
        assert_eq!(
            (deck, deck_masked),
            super::super::unit_states("g510-g502-deck.service", true).unwrap()
        );
    }
}
