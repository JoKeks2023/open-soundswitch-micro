//! A pseudo terminal under a fixed path that looks like a serial USB DMX interface.
//! It exists while the interface is plugged in. A link inside /dev needs root.

use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{symlink, FileTypeExt, PermissionsExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::hub::{log, Hub, Kind, Source};
use crate::widget::{Event, Widget};

/// OLA searches for this prefix. macOS does not let anybody, not even root, add links to /dev.
#[cfg(target_os = "macos")]
pub const DEFAULT_PATH: Option<&str> = None;
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_PATH: Option<&str> = Some("/dev/ttyUSB-SoundSwitch");

const PRIORITY: u8 = 100;

enum Input<'a> {
    Data(&'a [u8]),
    Nothing,
    /// Nobody has the port open.
    Closed,
}

struct Port {
    path: String,
    master: OwnedFd,
}

impl Port {
    fn open(path: &str) -> Result<Port, String> {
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
        Ok(Port { path: path.to_string(), master })
    }

    /// Waits up to 100 ms.
    fn read<'a>(&self, buffer: &'a mut [u8]) -> Input<'a> {
        let mut poll = libc::pollfd { fd: self.master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: valid pointers and lengths for the duration of the calls.
        let count = unsafe {
            if libc::poll(&mut poll, 1, 100) <= 0 {
                return Input::Nothing;
            }
            libc::read(self.master.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len())
        };
        match count {
            1.. => Input::Data(&buffer[..count as usize]),
            _ => Input::Closed,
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
        let _ = fs::remove_file(&self.path);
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
            Ok(port) => port,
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
