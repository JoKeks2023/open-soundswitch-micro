//! Local control socket for the menu bar app and `ssmicro status`.
//! One JSON object per line in each direction:
//!   {"cmd":"status"}  {"cmd":"levels"}  {"cmd":"blackout"}  {"cmd":"set","config":{...}}

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::hub::{log, Config, Hub};
use crate::serial::{make_public, remove_stale_socket};

#[cfg(target_os = "macos")]
pub const DEFAULT_PATH: &str = "/var/run/ssmicro.sock";
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_PATH: &str = "/run/ssmicro.sock";

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
enum Command {
    Status,
    Levels,
    Blackout,
    Set { config: Config },
}

pub fn start(hub: Arc<Hub>, path: String) -> Result<(), String> {
    remove_stale_socket(&path);
    let listener = UnixListener::bind(&path).map_err(|e| format!("cannot create {path}: {e}"))?;
    make_public(&path).map_err(|e| format!("{path}: {e}"))?;
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // One client at a time is enough, and a stuck one is dropped after a second.
            if let Err(error) = serve(&hub, stream) {
                log(&format!("control connection: {error}"));
            }
        }
    });
    Ok(())
}

fn serve(hub: &Hub, stream: UnixStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut line = String::new();
    BufReader::new((&stream).take(4096)).read_line(&mut line)?;
    let answer = match serde_json::from_str(&line) {
        Ok(Command::Status) => json!(hub.status()),
        Ok(Command::Levels) => json!({ "levels": hub.levels().to_vec() }),
        Ok(Command::Blackout) => {
            hub.blackout();
            json!({ "ok": true })
        }
        Ok(Command::Set { config }) => match hub.set_config(config) {
            Ok(()) => json!(hub.status()),
            Err(error) => json!({ "error": error }),
        },
        Err(error) => json!({ "error": error.to_string() }),
    };
    (&stream).write_all(format!("{answer}\n").as_bytes())
}

pub fn request(path: &str, command: &Value) -> Result<Value, String> {
    let ask = || -> std::io::Result<String> {
        let mut stream = UnixStream::connect(path)?;
        stream.write_all(format!("{command}\n").as_bytes())?;
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer)?;
        Ok(answer)
    };
    let answer = ask().map_err(|e| format!("the driver does not answer at {path}: {e}"))?;
    serde_json::from_str(&answer).map_err(|e| e.to_string())
}
