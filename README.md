# open-soundswitch-micro

Use the **SoundSwitch DMX Micro Interface** with any lighting software, not only with SoundSwitch.

- **Over sACN and Art-Net** from programs on the same computer, such as Lightkey, or from iPads,
  phones and lighting desks on the network (macOS, Linux, Windows)
- **As a USB interface** in [OLA](https://www.openlighting.org/ola/) (Linux)

This is an independent project. It is not made or supported by SoundSwitch or inMusic, and
SoundSwitch is a trademark of its owner.

## Status

| | Tested |
|---|---|
| macOS, product 0x005A | USB output with a real interface; sACN from the OLA server that Lightkey uses. Fixtures and the Lightkey app itself: not yet |
| Linux | Automated tests with a simulated interface. Real interface: not yet |
| Windows | Builds, unit tests only. Real interface: not yet |

Reports are welcome as issues.

## macOS

Needs macOS 14, Xcode and [Rust](https://rustup.rs).

```sh
macos/build.sh
cp -R "build/Micro DMX.app" /Applications/
open "/Applications/Micro DMX.app"
```

Click the lamp in the menu bar, then *Install Driver*, and allow it in System Settings. The driver
runs in the background from then on, even without the app. The app shows what is going on and
switches Art-Net and sACN on: *This Mac* accepts only programs on the same Mac, *Network* everybody.

**Lightkey:** sACN from this Mac is on by default. In Lightkey, choose *Lightkey > Manage Fixtures*
and patch the output universe to sACN universe 1. If macOS asks, allow Lightkey to use the local
network.

The interface does not show up in Lightkey's list of USB interfaces. Lightkey only looks for serial
ports in `/dev`, and macOS lets nobody but device drivers add one there. That would take a DriverKit
extension, for which Apple has to grant an entitlement.

## Linux

```sh
cargo build --release --manifest-path driver/Cargo.toml
sudo cp driver/target/release/ssmicro /usr/local/bin/
sudo cp linux/ssmicro.service /etc/systemd/system/
sudo systemctl enable --now ssmicro
```

OLA finds the interface as `/dev/ttyUSB-SoundSwitch`, up to 20 seconds after plugging it in. For Art-Net and sACN, add for example
`--artnet network:0 --sacn local:1` to the command in the service file.

## Windows

```
cargo build --release --manifest-path driver\Cargo.toml
driver\target\release\ssmicro.exe run --artnet local --sacn local
```

The interface needs the WinUSB driver: either the one that comes with the SoundSwitch software or
WinUSB installed with [Zadig](https://zadig.akeo.ie). Then select Art-Net universe 0 or sACN
universe 1 in the lighting software. There is no virtual USB interface on Windows, because that
would take a signed kernel driver.

## Good to know

- Only one program can use the interface, so quit SoundSwitch. One interface is supported.
- With several senders, the higher sACN priority wins; otherwise the first one keeps control until it
  has been silent for 2.5 seconds. When a sender stops, the last look is held.
- Art-Net and sACN have no passwords. In *Network* mode everybody on the network can control the lights.
- `ssmicro help` lists all options, `ssmicro set 1=255` tests a fixture without other software.

## How it works

```
Art-Net, sACN ── UDP ────────────────────────────────────────────────┐
OLA on Linux ── virtual serial port, Enttec DMX USB Pro protocol ────┴─ ssmicro ── USB ── interface
```

The driver is a normal background program, not a kernel extension. On Linux it needs root to create
the port in `/dev` and to open the interface. In OLA it identifies itself by its own name, with a manufacturer ID from
the ESTA prototype range.

### USB protocol

Vendor 0x15E4, product 0x005A (newer) or 0x0053 (older). Full speed, one vendor specific interface
with a single bulk OUT endpoint 0x01. The interface never answers.

| Bytes | Meaning |
|---|---|
| 0-3 | `73 54 52 74` ("sTRt") |
| 4-5 | message type: 1 = DMX, 2 = control |
| 6-7 | number of bytes that follow |
| 8-9 | DMX: output, always 0; control: parameter |
| 10- | DMX: 512 channel values; control: 16 bit value |

Numbers are little endian. After opening, parameter 0 is set to 1 and parameter 1 to 0xFFFF; what
that does is unknown. The field names are an interpretation of the known packets.

The packets were first published in
[qlcplus-soundswitch-integration](https://github.com/jloops412/qlcplus-soundswitch-integration)
(Apache 2.0), and [PanoramicData.Dmx](https://github.com/panoramicdata/PanoramicData.Dmx) lists
product 0x005A as working. This is an independent implementation.

## Development

```sh
cargo test --manifest-path driver/Cargo.toml
cargo build --manifest-path driver/Cargo.toml
python3 tests/end_to_end.py network     # sACN, Art-Net, settings; simulated interface
python3 tests/end_to_end.py sacn        # DMX from an OLA server over sACN; simulated interface
python3 tests/end_to_end.py ola         # through an OLA server; simulated interface
python3 tests/end_to_end.py hardware    # the same with the real one, all channels zero
```

For work on the app, start `ssmicro run --simulate --control /tmp/dmx.sock` and run
`MICRODMX_SOCKET=/tmp/dmx.sock "build/Micro DMX.app/Contents/MacOS/MicroDMX"`.

## License

MIT
