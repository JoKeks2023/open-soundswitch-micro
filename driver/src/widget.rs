//! The serial protocol of the Enttec DMX USB Pro, plus the OLA extension messages for names.
//! Frame: 0x7E, label, length (little endian, 2 bytes), data, 0xE7

use crate::usb::SLOTS;

const START: u8 = 0x7E;
const END: u8 = 0xE7;
const MAX_LENGTH: usize = 600;
const GET_PARAMETERS: u8 = 3;
const SEND_DMX: u8 = 6;
const GET_SERIAL: u8 = 10;
const GET_MANUFACTURER: u8 = 77;
const GET_DEVICE: u8 = 78;

/// From the ESTA range for prototypes: this is neither Enttec nor a registered manufacturer.
pub const MANUFACTURER_ID: u16 = 0x7FF0;
/// Below 2.4 on purpose: software then does not try RDM, which this hardware cannot do.
const FIRMWARE: u16 = 0x0100;

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Send these bytes back to the software.
    Reply(Vec<u8>),
    Dmx(Vec<u8>),
}

pub struct Widget {
    serial: u32,
    buffer: Vec<u8>,
}

impl Widget {
    /// The USB serial number becomes a stable eight digit one (one decimal digit per nibble).
    pub fn new(usb_serial: &str) -> Widget {
        let mut hash = 0xCBF2_9CE4_8422_2325u64;
        for byte in usb_serial.bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
        }
        let mut serial = 0;
        for _ in 0..8 {
            serial = serial << 4 | (hash % 10) as u32;
            hash /= 10;
        }
        Widget { serial, buffer: Vec::new() }
    }

    /// Feeds received bytes, in pieces of any size, and returns what has to happen.
    pub fn receive(&mut self, bytes: &[u8]) -> Vec<Event> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        let mut position = 0;
        while position < self.buffer.len() {
            let rest = &self.buffer[position..];
            if rest[0] != START {
                position += 1;
                continue;
            }
            if rest.len() < 4 {
                break;
            }
            let length = usize::from(u16::from_le_bytes([rest[2], rest[3]]));
            if length <= MAX_LENGTH && rest.len() < length + 5 {
                break;
            }
            if length > MAX_LENGTH || rest[length + 4] != END {
                // Not a frame after all: look for the next start byte right behind this one.
                position += 1;
                continue;
            }
            events.extend(self.handle(rest[1], &rest[4..length + 4]));
            position += length + 5;
        }
        self.buffer.drain(..position);
        events
    }

    fn handle(&self, label: u8, data: &[u8]) -> Option<Event> {
        let reply = |data: &[u8]| Some(Event::Reply(frame(label, data)));
        let named = |id: u16, name: &str| reply(&[&id.to_le_bytes(), name.as_bytes()].concat());
        match label {
            // Only start code 0 is dimmer data.
            SEND_DMX if data.first() == Some(&0) => {
                Some(Event::Dmx(data[1..].iter().copied().take(SLOTS).collect()))
            }
            // Firmware, break 9 * 10.67 us, mark after break 1 * 10.67 us, 40 frames/s.
            GET_PARAMETERS => reply(&[&FIRMWARE.to_le_bytes()[..], &[9, 1, 40]].concat()),
            GET_SERIAL => reply(&self.serial.to_le_bytes()),
            // Names have at most 32 bytes: receivers copy the reply into a fixed buffer.
            GET_MANUFACTURER => named(MANUFACTURER_ID, "SoundSwitch"),
            GET_DEVICE => named(1, "DMX Micro Interface"),
            _ => None,
        }
    }
}

pub fn frame(label: u8, data: &[u8]) -> Vec<u8> {
    let mut frame = vec![START, label];
    frame.extend_from_slice(&(data.len() as u16).to_le_bytes());
    frame.extend_from_slice(data);
    frame.push(END);
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        let mut widget = Widget::new("x");
        widget.serial = 0x1234_5678;
        let mut ask = |label, data: &[u8]| widget.receive(&frame(label, data));
        let mut name = vec![0xF0, 0x7F];
        name.extend_from_slice(b"SoundSwitch");
        assert_eq!(ask(77, &[]), [Event::Reply(frame(77, &name))]);
        assert_eq!(ask(10, &[]), [Event::Reply(frame(10, &[0x78, 0x56, 0x34, 0x12]))]);
        assert_eq!(ask(3, &[0, 0]), [Event::Reply(frame(3, &[0, 1, 9, 1, 40]))]);
        assert_eq!(ask(99, &[]), []);
        assert_eq!(ask(6, &[0xCC, 1]), []);
    }

    #[test]
    fn dmx_byte_by_byte() {
        // The values contain start and end bytes, which must not confuse the parser.
        let slots: Vec<u8> = (0..512).map(|i| i as u8).collect();
        let bytes = frame(6, &[&[0], &slots[..]].concat()).repeat(2);
        let mut widget = Widget::new("x");
        let events: Vec<Event> = bytes.iter().flat_map(|b| widget.receive(&[*b])).collect();
        assert_eq!(events, [Event::Dmx(slots.clone()), Event::Dmx(slots)]);
    }

    #[test]
    fn recovers_after_truncated_frame_and_garbage() {
        let good = frame(6, &[&[0], &[5; 512][..]].concat());
        let mut widget = Widget::new("x");
        let mut events = widget.receive(&good[..300]);
        for _ in 0..3 {
            events.extend(widget.receive(&good));
        }
        assert!(events.len() >= 2);
        assert_eq!(events.last(), Some(&Event::Dmx(vec![5; 512])));

        let garbage = [&[1, 2, 0x7E, 6, 0xFF, 0xFF][..], &frame(6, &[0, 9])].concat();
        assert_eq!(Widget::new("x").receive(&garbage), [Event::Dmx(vec![9])]);
    }

    #[test]
    fn serial_is_decimal() {
        let serial = Widget::new("ABC").serial;
        assert!((0..8).all(|i| serial >> (i * 4) & 0xF < 10));
    }
}
