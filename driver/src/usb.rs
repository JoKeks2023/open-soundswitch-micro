//! USB side: wire format, device access and the output loop.
//!
//! Every message goes to bulk OUT endpoint 0x01 and starts with a 10 byte header:
//! "sTRt", type (1 = DMX, 2 = control), number of bytes that follow, output or parameter;
//! all numbers are 16 bit little endian. The interface never answers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nusb::transfer::{Bulk, Out};
use nusb::{Endpoint, Interface, MaybeFuture};

use crate::hub::{log, Device, Hub};

pub const SLOTS: usize = 512;
const VENDOR_ID: u16 = 0x15E4;
/// 0x0053 = older revision, 0x005A = newer revision. Same descriptors, same packets.
const PRODUCT_IDS: [u16; 2] = [0x005A, 0x0053];
const FRAME_INTERVAL: Duration = Duration::from_millis(25);

/// Sent once after opening. The meaning of the two parameters is not known.
const INITIALIZATION: [[u8; 12]; 2] = [
    [b's', b'T', b'R', b't', 2, 0, 4, 0, 0, 0, 1, 0],
    [b's', b'T', b'R', b't', 2, 0, 4, 0, 1, 0, 0xFF, 0xFF],
];

pub fn dmx_packet(slots: &[u8; SLOTS]) -> Vec<u8> {
    let mut packet = vec![b's', b'T', b'R', b't', 1, 0, 0x02, 0x02, 0, 0];
    packet.extend_from_slice(slots);
    packet
}

pub enum Output {
    Usb {
        endpoint: Endpoint<Bulk, Out>,
        _interface: Interface,
    },
    /// Accepts everything, for testing without hardware.
    Simulated,
}

impl Output {
    pub fn open() -> Result<(Output, Device), String> {
        let info = nusb::list_devices()
            .wait()
            .map_err(|e| format!("cannot list USB devices: {e}"))?
            .find(|d| d.vendor_id() == VENDOR_ID && PRODUCT_IDS.contains(&d.product_id()))
            .ok_or("no SoundSwitch DMX Micro Interface is connected")?;
        let busy = |e: nusb::Error| format!("cannot open the interface, is another program using it? {e}");
        let device = info.open().wait().map_err(busy)?;
        let interface = device.claim_interface(0).wait().map_err(busy)?;
        let endpoint = interface.endpoint::<Bulk, Out>(0x01).map_err(busy)?;
        let mut output = Output::Usb { endpoint, _interface: interface };
        for packet in INITIALIZATION {
            output.write(packet.to_vec())?;
        }
        std::thread::sleep(Duration::from_millis(200));
        let device = Device {
            name: info.product_string().unwrap_or("SoundSwitch DMX Micro Interface").to_string(),
            usb_id: format!("{:04x}:{:04x}", info.vendor_id(), info.product_id()),
            serial: info.serial_number().unwrap_or_default().to_string(),
        };
        Ok((output, device))
    }

    pub fn simulated() -> (Output, Device) {
        let device = Device {
            name: "Simulated interface".into(),
            usb_id: "0000:0000".into(),
            serial: "simulated".into(),
        };
        (Output::Simulated, device)
    }

    pub fn send(&mut self, slots: &[u8; SLOTS]) -> Result<(), String> {
        self.write(dmx_packet(slots))
    }

    pub fn blackout(&mut self) {
        for _ in 0..3 {
            let _ = self.send(&[0; SLOTS]);
            std::thread::sleep(FRAME_INTERVAL);
        }
    }

    fn write(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let Output::Usb { endpoint, .. } = self else { return Ok(()) };
        let length = bytes.len();
        let done = endpoint.transfer_blocking(bytes.into(), Duration::from_millis(500));
        done.status.map_err(|e| format!("USB write failed: {e}"))?;
        if done.actual_len != length {
            return Err(format!("USB write failed: only {} of {length} bytes were sent", done.actual_len));
        }
        Ok(())
    }
}

/// Keeps sending the current levels and reconnects when the interface is replugged.
/// Returns after `stop` is set and a blackout has been sent.
pub fn run(hub: Arc<Hub>, simulate: bool, stop: Arc<AtomicBool>) {
    let mut output: Option<Output> = None;
    let mut last_error = String::new();
    let mut deadline = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let Some(open) = output.as_mut() else {
            match if simulate { Ok(Output::simulated()) } else { Output::open() } {
                Ok((opened, device)) => {
                    log(&format!("{} ({}) connected", device.name, device.usb_id));
                    hub.connected(device);
                    output = Some(opened);
                    last_error.clear();
                    deadline = Instant::now();
                }
                Err(error) => {
                    if error != last_error {
                        log(&format!("waiting: {error}"));
                        hub.disconnected(&error);
                        last_error = error;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            continue;
        };
        if let Err(error) = open.send(&hub.levels()) {
            log(&error);
            hub.disconnected(&error);
            last_error = error;
            output = None;
            continue;
        }
        hub.frame_sent();
        // Fixed schedule instead of a fixed pause; after a stall, do not catch up in a burst.
        deadline = (deadline + FRAME_INTERVAL).max(Instant::now());
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
    }
    if let Some(mut open) = output {
        open.blackout();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dmx_packet_layout() {
        let mut slots = [0; SLOTS];
        slots[0] = 7;
        slots[511] = 9;
        let packet = dmx_packet(&slots);
        assert_eq!(packet.len(), 522);
        assert_eq!(packet[..11], [0x73, 0x54, 0x52, 0x74, 1, 0, 2, 2, 0, 0, 7]);
        assert_eq!(packet[521], 9);
    }
}
