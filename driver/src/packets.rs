//! Network packet formats: sACN (ANSI E1.31) and Art-Net 4.

use std::net::Ipv4Addr;

/// From the ESTA range for prototypes: this is neither Enttec nor a registered manufacturer.
pub const MANUFACTURER_ID: u16 = 0x7FF0;
pub const SACN_PORT: u16 = 5568;
pub const ARTNET_PORT: u16 = 6454;
const ARTNET_ID: &[u8; 8] = b"Art-Net\0";

#[derive(Debug, PartialEq)]
pub struct Sacn<'a> {
    pub universe: u16,
    pub priority: u8,
    /// The sender ends its stream on purpose; there are no slots.
    pub terminated: bool,
    pub sender: &'a [u8],
    pub name: String,
    pub slots: &'a [u8],
}

pub fn sacn_group(universe: u16) -> Ipv4Addr {
    let [high, low] = universe.to_be_bytes();
    Ipv4Addr::new(239, 255, high, low)
}

/// Returns None for anything but plain DMX data. That includes preview data and alternate start
/// codes, neither of which may reach the fixtures.
pub fn parse_sacn(p: &[u8]) -> Option<Sacn<'_>> {
    if p.len() < 126
        || p[0..2] != [0x00, 0x10]
        || p[4..16] != *b"ASC-E1.17\0\0\0"
        || p[18..22] != [0, 0, 0, 4]
        || p[40..44] != [0, 0, 0, 2]
        || p[117..119] != [0x02, 0xA1]
        || p[112] & 0x80 != 0
    {
        return None;
    }
    let terminated = p[112] & 0x40 != 0;
    let count = usize::from(be16(p, 123));
    if !terminated && (!(1..=513).contains(&count) || p.len() < 125 + count || p[125] != 0) {
        return None;
    }
    let name = &p[44..108];
    let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
    Some(Sacn {
        universe: be16(p, 113),
        priority: p[108],
        terminated,
        sender: &p[22..38],
        name: String::from_utf8_lossy(name).into_owned(),
        slots: if terminated { &[] } else { &p[126..125 + count] },
    })
}

#[derive(Debug, PartialEq)]
pub enum ArtNet<'a> {
    Poll,
    Dmx { universe: u16, slots: &'a [u8] },
}

pub fn parse_artnet(p: &[u8]) -> Option<ArtNet<'_>> {
    if p.len() < 12 || p[..8] != *ARTNET_ID {
        return None;
    }
    match u16::from_le_bytes([p[8], p[9]]) {
        0x2000 => Some(ArtNet::Poll),
        0x5000 if p.len() > 18 => {
            let count = usize::from(be16(p, 16));
            if !(1..=512).contains(&count) || p.len() < 18 + count {
                return None;
            }
            let universe = u16::from_le_bytes([p[14], p[15] & 0x7F]);
            Some(ArtNet::Dmx { universe, slots: &p[18..18 + count] })
        }
        _ => None,
    }
}

/// Tells controllers that search for nodes about this one.
pub fn artnet_poll_reply(address: Ipv4Addr, universe: u16) -> Vec<u8> {
    let mut p = vec![0; 239];
    p[..8].copy_from_slice(ARTNET_ID);
    p[8..10].copy_from_slice(&0x2100u16.to_le_bytes());
    p[10..14].copy_from_slice(&address.octets());
    p[14..16].copy_from_slice(&ARTNET_PORT.to_le_bytes());
    p[17] = 1; // firmware version
    p[18] = (universe >> 8) as u8; // net
    p[19] = (universe >> 4 & 0xF) as u8; // sub-net
    p[21] = 0xFF; // OEM code "unknown"
    p[24..26].copy_from_slice(&MANUFACTURER_ID.to_le_bytes());
    put_text(&mut p[26..44], "DMX Micro");
    put_text(&mut p[44..108], "SoundSwitch DMX Micro Interface");
    put_text(&mut p[108..172], "#0001 [0000] OK");
    p[173] = 1; // one port
    p[174] = 0x80; // which outputs DMX
    p[182] = 0x80; // and is active
    p[190] = (universe & 0xF) as u8;
    p[207..211].copy_from_slice(&address.octets());
    p[211] = 1; // bind index
    p[212] = 0x08; // 15 bit port addresses
    p
}

fn put_text(field: &mut [u8], text: &str) {
    field[..text.len()].copy_from_slice(text.as_bytes());
}

fn be16(p: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([p[i], p[i + 1]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sacn(options: u8, start_code: u8, slots: &[u8]) -> Vec<u8> {
        let mut p = vec![0; 126];
        p[1] = 0x10;
        p[4..13].copy_from_slice(b"ASC-E1.17");
        p[21] = 4;
        p[22] = 0xAB;
        p[43] = 2;
        p[44..48].copy_from_slice(b"Test");
        p[108] = 120;
        p[112] = options;
        p[113..115].copy_from_slice(&258u16.to_be_bytes());
        p[117..119].copy_from_slice(&[2, 0xA1]);
        p[123..125].copy_from_slice(&(slots.len() as u16 + 1).to_be_bytes());
        p[125] = start_code;
        p.extend_from_slice(slots);
        p
    }

    #[test]
    fn sacn_data() {
        let packet = sacn(0, 0, &[1, 2, 3]);
        let parsed = parse_sacn(&packet).unwrap();
        assert_eq!((parsed.universe, parsed.priority, parsed.name.as_str()), (258, 120, "Test"));
        assert_eq!(parsed.slots, [1, 2, 3]);
        assert_eq!(parse_sacn(&sacn(0, 0, &[9; 512])).unwrap().slots.len(), 512);
        assert_eq!(sacn_group(258), Ipv4Addr::new(239, 255, 1, 2));
    }

    #[test]
    fn sacn_rejects_what_must_not_reach_fixtures() {
        assert_eq!(parse_sacn(&sacn(0x80, 0, &[1])), None);
        assert_eq!(parse_sacn(&sacn(0, 0xDD, &[1])), None);
        let packet = sacn(0, 0, &[1, 2, 3]);
        assert_eq!(parse_sacn(&packet[..packet.len() - 1]), None);
        assert_eq!(parse_sacn(&[]), None);
        assert!(parse_sacn(&sacn(0x40, 0, &[1])).unwrap().terminated);
    }

    #[test]
    fn artnet() {
        let dmx = |tail: &[u8]| [&b"Art-Net\0\x00\x50\0\x0e\x01\0"[..], tail].concat();
        assert_eq!(
            parse_artnet(&dmx(&[2, 1, 0, 2, 50, 60])),
            Some(ArtNet::Dmx { universe: 258, slots: &[50, 60] })
        );
        assert_eq!(parse_artnet(&dmx(&[2, 1, 0, 4, 50, 60])), None);
        assert_eq!(parse_artnet(b"Art-Net\0\x00\x20\0\x0e\0\0"), Some(ArtNet::Poll));
        assert_eq!(parse_artnet(b"Art-Net\0"), None);

        let reply = artnet_poll_reply(Ipv4Addr::new(10, 0, 0, 5), 0x123);
        assert_eq!(reply.len(), 239);
        assert_eq!((reply[18], reply[19], reply[190]), (1, 2, 3));
    }
}
