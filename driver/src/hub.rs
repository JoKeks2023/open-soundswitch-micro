//! Shared state: current levels, who controls them, settings and what the status shows.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::usb::SLOTS;

/// A sender that is silent for this long loses control (E1.31 network data loss timeout).
const SOURCE_TIMEOUT: Duration = Duration::from_millis(2500);

pub fn log(message: &str) {
    println!("{message}");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reach {
    Off,
    /// Only programs on this computer.
    Local,
    Network,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listen {
    pub mode: Reach,
    pub universe: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub sacn: Listen,
    pub artnet: Listen,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            // On macOS this is how programs reach the interface, there is no virtual USB port.
            sacn: Listen { mode: if cfg!(target_os = "macos") { Reach::Local } else { Reach::Off }, universe: 1 },
            artnet: Listen { mode: Reach::Off, universe: 0 },
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=63999).contains(&self.sacn.universe) {
            return Err("the sACN universe must be 1 to 63999".into());
        }
        if self.artnet.universe > 32767 {
            return Err("the Art-Net universe must be 0 to 32767".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub name: String,
    pub usb_id: String,
    pub serial: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Serial,
    Sacn,
    Artnet,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
    pub kind: Kind,
    pub name: String,
    pub address: String,
    /// Tells apart several senders with the same address.
    #[serde(skip)]
    pub id: Vec<u8>,
}

#[derive(Serialize)]
pub struct Status {
    pub version: &'static str,
    pub device: Option<Device>,
    pub device_error: Option<String>,
    pub serial_port: Option<String>,
    pub serial_error: Option<String>,
    pub sacn_error: Option<String>,
    pub artnet_error: Option<String>,
    pub source: Option<Source>,
    pub frames_received: u64,
    pub frames_sent: u64,
    pub config: Config,
}

struct Active {
    source: Source,
    priority: u8,
    last_seen: Instant,
}

struct Inner {
    config: Config,
    levels: [u8; SLOTS],
    active: Option<Active>,
    device: Option<Device>,
    device_error: Option<String>,
    serial_port: Option<String>,
    serial_error: Option<String>,
    sacn_error: Option<String>,
    artnet_error: Option<String>,
    frames_received: u64,
    frames_sent: u64,
}

pub struct Hub {
    config_file: Option<PathBuf>,
    inner: Mutex<Inner>,
}

impl Hub {
    pub fn new(config: Config, config_file: Option<PathBuf>) -> Hub {
        Hub {
            config_file,
            inner: Mutex::new(Inner {
                config,
                levels: [0; SLOTS],
                active: None,
                device: None,
                device_error: None,
                serial_port: None,
                serial_error: None,
                sacn_error: None,
                artnet_error: None,
                frames_received: 0,
                frames_sent: 0,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn config(&self) -> Config {
        self.lock().config
    }

    /// Applies and saves new settings.
    pub fn set_config(&self, config: Config) -> Result<(), String> {
        config.validate()?;
        if let Some(path) = &self.config_file {
            let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
            let temporary = path.with_extension("tmp");
            let folder = path.parent().unwrap_or(std::path::Path::new(""));
            std::fs::create_dir_all(folder)
                .and_then(|_| std::fs::write(&temporary, text))
                .and_then(|_| std::fs::rename(&temporary, path))
                .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
        }
        self.lock().config = config;
        Ok(())
    }

    /// Several senders must not flicker against each other: higher priority wins, otherwise the
    /// first one keeps control until it is silent.
    pub fn receive(&self, source: Source, priority: u8, data: &[u8], now: Instant) {
        let mut inner = self.lock();
        if let Some(active) = &inner.active {
            let alive = now.saturating_duration_since(active.last_seen) < SOURCE_TIMEOUT;
            if active.source != source && alive && priority <= active.priority {
                return;
            }
        }
        if inner.active.as_ref().map(|a| &a.source) != Some(&source) {
            log(&format!("receiving {:?} from {} {}", source.kind, source.name, source.address));
        }
        inner.active = Some(Active { source, priority, last_seen: now });
        let count = data.len().min(SLOTS);
        inner.levels[..count].copy_from_slice(&data[..count]);
        inner.levels[count..].fill(0);
        inner.frames_received += 1;
    }

    /// The sender announced its end. The last levels are held, like most DMX nodes do.
    pub fn terminate(&self, source: &Source) {
        let mut inner = self.lock();
        if inner.active.as_ref().map(|a| &a.source) == Some(source) {
            inner.active = None;
        }
    }

    /// Drops the active source if it came in this way, for example when that input is switched off.
    pub fn release(&self, kind: Kind) {
        let mut inner = self.lock();
        if inner.active.as_ref().map(|a| a.source.kind) == Some(kind) {
            inner.active = None;
        }
    }

    pub fn levels(&self) -> [u8; SLOTS] {
        self.lock().levels
    }

    pub fn blackout(&self) {
        self.lock().levels = [0; SLOTS];
    }

    pub fn connected(&self, device: Device) {
        let mut inner = self.lock();
        inner.device = Some(device);
        inner.device_error = None;
    }

    pub fn disconnected(&self, error: &str) {
        let mut inner = self.lock();
        inner.device = None;
        inner.device_error = Some(error.to_string());
    }

    pub fn device(&self) -> Option<Device> {
        self.lock().device.clone()
    }

    pub fn frame_sent(&self) {
        self.lock().frames_sent += 1;
    }

    pub fn set_serial(&self, port: Option<String>, error: Option<String>) {
        let mut inner = self.lock();
        inner.serial_port = port;
        inner.serial_error = error;
    }

    pub fn set_listen_error(&self, kind: Kind, error: Option<String>) {
        let mut inner = self.lock();
        match kind {
            Kind::Sacn => inner.sacn_error = error,
            Kind::Artnet => inner.artnet_error = error,
            Kind::Serial => inner.serial_error = error,
        }
    }

    pub fn status(&self) -> Status {
        let inner = self.lock();
        Status {
            version: env!("CARGO_PKG_VERSION"),
            device: inner.device.clone(),
            device_error: inner.device_error.clone(),
            serial_port: inner.serial_port.clone(),
            serial_error: inner.serial_error.clone(),
            sacn_error: inner.sacn_error.clone(),
            artnet_error: inner.artnet_error.clone(),
            source: inner
                .active
                .as_ref()
                .filter(|a| a.last_seen.elapsed() < SOURCE_TIMEOUT)
                .map(|a| a.source.clone()),
            frames_received: inner.frames_received,
            frames_sent: inner.frames_sent,
            config: inner.config,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str) -> Source {
        Source { kind: Kind::Sacn, name: name.into(), address: String::new(), id: vec![] }
    }

    #[test]
    fn first_source_keeps_control_until_silent() {
        let hub = Hub::new(Config::default(), None);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        hub.receive(source("a"), 100, &[1, 1], at(0));
        hub.receive(source("b"), 100, &[2], at(1000));
        assert_eq!(hub.levels()[..2], [1, 1]);
        hub.receive(source("b"), 100, &[2], at(2600));
        assert_eq!(hub.levels()[..2], [2, 0]);
        hub.receive(source("a"), 101, &[3], at(2700));
        assert_eq!(hub.levels()[0], 3);
        hub.terminate(&source("a"));
        hub.receive(source("b"), 1, &[4], at(2800));
        assert_eq!(hub.levels()[0], 4);
    }

    #[test]
    fn rejects_invalid_universes() {
        let mut config = Config::default();
        assert!(config.validate().is_ok());
        config.sacn.universe = 0;
        assert!(config.validate().is_err());
        config = Config::default();
        config.artnet.universe = 32768;
        assert!(config.validate().is_err());
    }
}
