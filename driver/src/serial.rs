//! A port under a fixed path that looks like a serial USB DMX interface.
//! On Linux it is a pseudo terminal that exists while the interface is plugged in; the link inside
//! /dev needs root. On macOS the driver extension in macos/SerialPort provides it: what lighting
//! software writes to one of its two ports arrives here at the other one.

use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(target_os = "macos")]
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::{symlink, FileTypeExt, PermissionsExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::hub::{log, Hub, Kind, Source};
use crate::widget::{Event, Widget};

/// OLA searches for this prefix.
#[cfg(target_os = "macos")]
pub const DEFAULT_PATH: Option<&str> = Some("/dev/cu.usbserial-SoundSwitch");
/// Our end of the driver extension. There is no other way: macOS does not let anybody, not even
/// root, add links to /dev.
#[cfg(target_os = "macos")]
const EXTENSION_END: &str = "/dev/cu.microdmx";
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_PATH: Option<&str> = Some("/dev/ttyUSB-SoundSwitch");

const PRIORITY: u8 = 100;

enum Input<'a> {
    Data(&'a [u8]),
    Nothing,
    /// Nobody has the port open.
    Closed,
    /// The port itself went away.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Gone,
}

struct Port {
    /// None if the driver extension provides the port.
    link: Option<String>,
    master: OwnedFd,
}

impl Port {
    /// Ok(None) if the driver extension is not installed.
    #[cfg(target_os = "macos")]
    fn open(path: &str) -> Result<Option<Port>, String> {
        if Some(path) != DEFAULT_PATH {
            return Port::create(path).map(Some);
        }
        let flags = libc::O_NOCTTY | libc::O_NONBLOCK;
        let file = match fs::OpenOptions::new().read(true).write(true).custom_flags(flags).open(EXTENSION_END) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{EXTENSION_END}: {error}")),
        };
        let fd = file.as_raw_fd();
        // SAFETY: valid descriptor and pointers for the duration of the calls.
        let ready = unsafe {
            let mut settings: libc::termios = std::mem::zeroed();
            libc::ioctl(fd, libc::TIOCEXCL as libc::c_ulong) == 0 && libc::tcgetattr(fd, &mut settings) == 0 && {
                libc::cfmakeraw(&mut settings);
                settings.c_cflag |= libc::CLOCAL | libc::CREAD;
                libc::cfsetspeed(&mut settings, libc::B115200);
                libc::tcsetattr(fd, libc::TCSANOW, &settings) == 0
            }
        };
        if !ready {
            return Err(format!("{EXTENSION_END}: {}", io::Error::last_os_error()));
        }
        Ok(Some(Port { link: None, master: file.into() }))
    }

    #[cfg(not(target_os = "macos"))]
    fn open(path: &str) -> Result<Option<Port>, String> {
        Port::create(path).map(Some)
    }

    fn create(path: &str) -> Result<Port, String> {
        let failed = |what: &str| format!("{what}: {}", io::Error::last_os_error());
        // SAFETY: plain libc calls; the descriptor is owned by `master` right after the check.
        let (master, target) = unsafe {
            let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            if fd < 0 {
                return Err(failed("cannot create a pseudo terminal"));
            }
            let master = OwnedFd::from_raw_fd(fd);
            let name = if libc::grantpt(fd) == 0 && libc::unlockpt(fd) == 0 {
                libc::ptsname(fd)
            } else {
                std::ptr::null_mut()
            };
            if name.is_null() {
                return Err(failed("cannot set up the pseudo terminal"));
            }
            libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            (master, CStr::from_ptr(name).to_string_lossy().into_owned())
        };
        // Real serial ports are usable without root as well.
        fs::set_permissions(&target, fs::Permissions::from_mode(0o666)).map_err(|e| format!("{target}: {e}"))?;
        // Replace a link left over from a crash, but never a real device or file.
        if let Ok(existing) = fs::symlink_metadata(path) {
            if !existing.file_type().is_symlink() {
                return Err(format!("{path} already exists and is not ours"));
            }
            let _ = fs::remove_file(path);
        }
        symlink(&target, path).map_err(|e| format!("cannot create {path}: {e}"))?;
        Ok(Port { link: Some(path.to_string()), master })
    }

    /// Waits up to 100 ms.
    fn read<'a>(&self, buffer: &'a mut [u8]) -> Input<'a> {
        let mut poll = libc::pollfd { fd: self.master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: valid pointers and lengths for the duration of the calls.
        let count = unsafe {
            if libc::poll(&mut poll, 1, 100) <= 0 {
                #[cfg(target_os = "macos")]
                if self.link.is_none() {
                    return self.other_end();
                }
                return Input::Nothing;
            }
            libc::read(self.master.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len())
        };
        match count {
            1.. => Input::Data(&buffer[..count as usize]),
            #[cfg(target_os = "macos")]
            _ if self.link.is_none() => match io::Error::last_os_error().kind() {
                io::ErrorKind::WouldBlock if count < 0 => Input::Nothing,
                _ => Input::Gone,
            },
            _ => Input::Closed,
        }
    }

    /// The extension reports a program at the other end as the carrier signal.
    #[cfg(target_os = "macos")]
    fn other_end(&self) -> Input<'static> {
        let mut signals: libc::c_int = 0;
        // SAFETY: valid descriptor and pointer.
        match unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCMGET, &mut signals) } {
            0 if signals & libc::TIOCM_CAR != 0 => Input::Nothing,
            0 => Input::Closed,
            _ => Input::Gone,
        }
    }

    /// Replies are a few bytes. If they do not fit, the software is not reading and will ask again.
    fn write(&self, bytes: &[u8]) {
        // SAFETY: valid pointer and length.
        unsafe { libc::write(self.master.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        if let Some(path) = &self.link {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn run(hub: Arc<Hub>, path: String, stop: Arc<AtomicBool>) {
    let source = Source { kind: Kind::Serial, name: String::new(), address: String::new(), id: vec![] };
    let mut buffer = [0; 4096];
    let mut last_error = String::new();
    let mut announced = None;
    while !stop.load(Ordering::Relaxed) {
        let Some(device) = hub.device() else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let port = match Port::open(&path) {
            Ok(Some(port)) => port,
            Ok(None) => {
                hub.set_serial(None, None);
                last_error.clear();
                announced = None;
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(error) => {
                if error != last_error {
                    log(&error);
                    hub.set_serial(None, Some(error.clone()));
                    last_error = error;
                }
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        last_error.clear();
        if announced != Some(device.serial.clone()) {
            log(&format!("available as {path}"));
            announced = Some(device.serial.clone());
        }
        hub.set_serial(Some(path.clone()), None);
        let mut widget = Widget::new(&device.serial);
        let mut used = false;
        while !stop.load(Ordering::Relaxed) && hub.device().is_some() {
            let data = match port.read(&mut buffer) {
                Input::Data(data) => data,
                Input::Nothing => continue,
                // The software quit. Linux keeps its exclusive lock on the pseudo terminal for as
                // long as our side is open, so the next program needs a new one.
                Input::Closed if used => break,
                Input::Gone => break,
                Input::Closed => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            };
            used = true;
            for event in widget.receive(data) {
                match event {
                    Event::Reply(bytes) => port.write(&bytes),
                    Event::Dmx(slots) => hub.receive(source.clone(), PRIORITY, &slots, Instant::now()),
                }
            }
        }
        hub.release(Kind::Serial);
        if hub.device().is_none() {
            hub.set_serial(None, None);
            announced = None;
        }
    }
}

/// Removes a socket left over from a crash, but nothing else.
pub fn remove_stale_socket(path: &str) {
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        let _ = fs::remove_file(path);
    }
}

pub fn make_public(path: &str) -> io::Result<()> {
    let path = CString::new(path)?;
    // SAFETY: valid C string.
    match unsafe { libc::chmod(path.as_ptr(), 0o666) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}
