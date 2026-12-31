// The control socket and the virtual port, which use the rest of it, do not exist on Windows.
#[cfg_attr(not(unix), allow(dead_code))]
mod hub;
mod network;
mod packets;
mod usb;
#[cfg(any(unix, test))]
mod widget;

#[cfg(unix)]
mod control;
#[cfg(unix)]
mod serial;

use std::path::PathBuf;
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use hub::{log, Config, Hub, Listen, Reach};
use usb::{Output, SLOTS};

const USAGE: &str = "\
ssmicro - driver and network node for the SoundSwitch DMX Micro Interface

ssmicro run [options]
    --sacn MODE[:UNIVERSE]     off, local (this computer only) or network; universe 1;
                               default on macOS local, otherwise off
    --artnet MODE[:UNIVERSE]   the same for Art-Net; default off, universe 0
    --config FILE              load settings from FILE and save changes there
    --simulate                 pretend that an interface is connected
    --verbose                  print frame rates
  macOS and Linux:
    --serial PATH              path of the virtual USB port; default on Linux is
                               /dev/ttyUSB-SoundSwitch (needs root), on macOS the
                               port of the driver extension, if installed
    --no-serial                no virtual USB port
    --control PATH             socket for the menu bar app and `ssmicro status`

ssmicro info                   show the connected interface
ssmicro set CHANNEL=VALUE ...  output fixed values until Ctrl+C, e.g. ssmicro set 1=255
ssmicro status [SOCKET]        show what the running driver does (macOS and Linux)";

fn fail(message: &str) -> ! {
    eprintln!("ssmicro: {message}");
    exit(1)
}

fn parse_listen(text: &str, default_universe: u16) -> Option<Listen> {
    let (mode, universe) = match text.split_once(':') {
        Some((mode, universe)) => (mode, universe.parse().ok()?),
        None => (text, default_universe),
    };
    let mode = match mode {
        "off" => Reach::Off,
        "local" => Reach::Local,
        "network" => Reach::Network,
        _ => return None,
    };
    Some(Listen { mode, universe })
}

fn stop_flag() -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        if let Err(error) = signal_hook::flag::register(signal, stop.clone()) {
            fail(&format!("cannot handle signals: {error}"));
        }
    }
    stop
}

fn load_config(path: &PathBuf) -> Config {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Config::default(),
        Err(error) => fail(&format!("{}: {error}", path.display())),
    };
    match serde_json::from_str::<Config>(&text).map_err(|e| e.to_string()).and_then(|c| c.validate().map(|_| c)) {
        Ok(config) => config,
        Err(error) => {
            // A damaged file must not keep the lights off.
            log(&format!("ignoring {}: {error}", path.display()));
            Config::default()
        }
    }
}

fn run(arguments: &[String]) {
    let mut sacn = None;
    let mut artnet = None;
    let mut config_file = None;
    let mut simulate = false;
    let mut verbose = false;
    #[cfg(unix)]
    let mut serial_path = serial::DEFAULT_PATH.map(str::to_string);
    #[cfg(unix)]
    let mut control_path = None;

    let mut rest = arguments.iter();
    while let Some(option) = rest.next() {
        let mut value = || rest.next().unwrap_or_else(|| fail(&format!("{option} needs a value")));
        match option.as_str() {
            "--sacn" => sacn = Some(parse_listen(value(), 1).unwrap_or_else(|| fail("--sacn: see ssmicro help"))),
            "--artnet" => artnet = Some(parse_listen(value(), 0).unwrap_or_else(|| fail("--artnet: see ssmicro help"))),
            "--config" => config_file = Some(PathBuf::from(value())),
            "--simulate" => simulate = true,
            "--verbose" => verbose = true,
            #[cfg(unix)]
            "--serial" => serial_path = Some(value().clone()),
            #[cfg(unix)]
            "--no-serial" => serial_path = None,
            #[cfg(unix)]
            "--control" => control_path = Some(value().clone()),
            _ => fail(&format!("unknown option {option}\n\n{USAGE}")),
        }
    }

    let mut config = config_file.as_ref().map(load_config).unwrap_or_default();
    config.sacn = sacn.unwrap_or(config.sacn);
    config.artnet = artnet.unwrap_or(config.artnet);
    if let Err(error) = config.validate() {
        fail(&error);
    }

    let stop = stop_flag();
    let hub = Arc::new(Hub::new(config, config_file));
    #[cfg(unix)]
    if let Some(path) = &control_path {
        if let Err(error) = control::start(hub.clone(), path.clone()) {
            fail(&error);
        }
    }
    network::start(hub.clone());
    #[cfg(unix)]
    let serial_thread = serial_path.map(|path| {
        let (hub, stop) = (hub.clone(), stop.clone());
        std::thread::spawn(move || serial::run(hub, path, stop))
    });
    if verbose {
        let hub = hub.clone();
        std::thread::spawn(move || {
            let mut last = (0, 0);
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let status = hub.status();
                let (received, sent) = (status.frames_received, status.frames_sent);
                let rate = |now: u64, before: u64| (now - before) as f64 / 2.0;
                log(&format!("received {:.1} frames/s, sent {:.1} frames/s", rate(received, last.0), rate(sent, last.1)));
                last = (received, sent);
            }
        });
    }

    usb::run(hub, simulate, stop);

    #[cfg(unix)]
    {
        if let Some(thread) = serial_thread {
            let _ = thread.join();
        }
        if let Some(path) = control_path {
            serial::remove_stale_socket(&path);
        }
    }
}

fn open() -> (Output, hub::Device) {
    Output::open().unwrap_or_else(|error| fail(&error))
}

fn set(arguments: &[String]) {
    let mut levels = [0; SLOTS];
    if arguments.is_empty() {
        fail(USAGE);
    }
    for argument in arguments {
        let parsed = argument
            .split_once('=')
            .and_then(|(channel, value)| Some((channel.parse::<usize>().ok()?, value.parse::<u8>().ok()?)))
            .filter(|(channel, _)| (1..=SLOTS).contains(channel));
        let Some((channel, value)) = parsed else {
            fail(&format!("expected CHANNEL=VALUE with channel 1-512 and value 0-255, got {argument}"));
        };
        levels[channel - 1] = value;
    }
    let stop = stop_flag();
    let (mut output, device) = open();
    println!("sending to {}, stop with Ctrl+C", device.name);
    while !stop.load(Ordering::Relaxed) {
        if let Err(error) = output.send(&levels) {
            fail(&error);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    output.blackout();
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let rest = arguments.get(1..).unwrap_or_default();
    match arguments.first().map(String::as_str) {
        Some("run") => run(rest),
        Some("set") => set(rest),
        Some("info") => {
            let (_, device) = open();
            println!("{} ({}), serial number {}", device.name, device.usb_id, device.serial);
        }
        #[cfg(unix)]
        Some("status") => {
            let path = rest.first().map_or(control::DEFAULT_PATH, String::as_str);
            match control::request(path, &serde_json::json!({ "cmd": "status" })) {
                Ok(status) => println!("{status:#}"),
                Err(error) => fail(&error),
            }
        }
        None | Some("help" | "--help" | "-h") => println!("{USAGE}"),
        Some(other) => fail(&format!("unknown command {other}\n\n{USAGE}")),
    }
}
