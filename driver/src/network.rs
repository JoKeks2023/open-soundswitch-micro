//! Receives sACN and Art-Net. Each protocol has its own thread that follows the settings.

use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

use crate::hub::{log, Hub, Kind, Listen, Reach, Source};
use crate::packets::*;

/// How often to look for new network interfaces.
const REFRESH: Duration = Duration::from_secs(5);
const ARTNET_PRIORITY: u8 = 100;

pub fn start(hub: Arc<Hub>) {
    for kind in [Kind::Sacn, Kind::Artnet] {
        let hub = hub.clone();
        std::thread::spawn(move || listen(&hub, kind));
    }
}

fn listen(hub: &Hub, kind: Kind) {
    let port = if kind == Kind::Sacn { SACN_PORT } else { ARTNET_PORT };
    let mut current: Option<(Listen, UdpSocket)> = None;
    let mut refresh_at = Instant::now();
    let mut own_addresses: Vec<Ipv4Addr> = Vec::new();
    let mut buffer = [0; 2048];
    loop {
        let config = hub.config();
        let wanted = if kind == Kind::Sacn { config.sacn } else { config.artnet };
        if current.as_ref().map(|c| c.0) != Some(wanted) {
            if current.take().is_some() {
                hub.release(kind);
            }
            if wanted.mode == Reach::Off {
                hub.set_listen_error(kind, None);
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            match open(port) {
                Ok(socket) => {
                    log(&format!("listening for {kind:?} universe {} ({:?})", wanted.universe, wanted.mode));
                    hub.set_listen_error(kind, None);
                    current = Some((wanted, socket));
                    refresh_at = Instant::now();
                }
                Err(error) => {
                    hub.set_listen_error(kind, Some(format!("UDP port {port}: {error}")));
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        let Some((_, socket)) = &current else { continue };

        if Instant::now() >= refresh_at {
            refresh_at = Instant::now() + REFRESH;
            own_addresses = ipv4_addresses();
            if kind == Kind::Sacn {
                for address in &own_addresses {
                    // Fails when already joined, which is fine.
                    let _ = socket.join_multicast_v4(&sacn_group(wanted.universe), address);
                }
            }
        }

        let (length, sender) = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            Err(error) => {
                use std::io::ErrorKind::{TimedOut, WouldBlock};
                if !matches!(error.kind(), TimedOut | WouldBlock) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                continue;
            }
        };
        let IpAddr::V4(address) = sender.ip() else { continue };
        if wanted.mode == Reach::Local && !address.is_loopback() && !own_addresses.contains(&address) {
            continue;
        }
        let packet = &buffer[..length];
        if kind == Kind::Sacn {
            let Some(data) = parse_sacn(packet).filter(|d| d.universe == wanted.universe) else { continue };
            let source = Source { kind, name: data.name, address: address.to_string(), id: data.sender.to_vec() };
            if data.terminated {
                hub.terminate(&source);
            } else {
                hub.receive(source, data.priority, data.slots, Instant::now());
            }
        } else {
            match parse_artnet(packet) {
                Some(ArtNet::Dmx { universe, slots }) if universe == wanted.universe => {
                    let source = Source { kind, name: String::new(), address: address.to_string(), id: vec![] };
                    hub.receive(source, ARTNET_PRIORITY, slots, Instant::now());
                }
                Some(ArtNet::Poll) => {
                    if let Some(own) = address_towards(address) {
                        let reply = artnet_poll_reply(own, wanted.universe);
                        let _ = socket.send_to(&reply, SocketAddrV4::new(address, ARTNET_PORT));
                    }
                }
                _ => {}
            }
        }
    }
}

/// Shares the port with other lighting software on this computer.
fn open(port: u16) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    // On Linux this would distribute packets between the programs instead of duplicating them.
    #[cfg(target_os = "macos")]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    Ok(socket)
}

pub fn ipv4_addresses() -> Vec<Ipv4Addr> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    interfaces
        .iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        })
        .collect()
}

/// Our address on the network that leads to `target`. Connecting UDP sends nothing.
fn address_towards(target: Ipv4Addr) -> Option<Ipv4Addr> {
    let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    probe.connect((target, ARTNET_PORT)).ok()?;
    match probe.local_addr().ok()?.ip() {
        IpAddr::V4(address) => Some(address),
        IpAddr::V6(_) => None,
    }
}
