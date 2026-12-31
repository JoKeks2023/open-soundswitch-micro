<div align="center">

# open-soundswitch-micro

**Use the SoundSwitch DMX Micro Interface with any lighting software.**

[![CI](https://github.com/JoKeks2023/open-soundswitch-micro/actions/workflows/ci.yml/badge.svg)](https://github.com/JoKeks2023/open-soundswitch-micro/actions/workflows/ci.yml)
![macOS, Linux, Windows](https://img.shields.io/badge/runs%20on-macOS%20%7C%20Linux%20%7C%20Windows-blue)
[![MIT license](https://img.shields.io/badge/license-MIT-green)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/panel-dark.png">
  <img src="docs/panel-light.png" width="320" alt="The Micro DMX menu bar app: interface connected, Art-Net off, sACN on for this Mac, universe 1">
</picture>

</div>

This small USB interface normally works only with the SoundSwitch app. This driver opens it up:

- **Lightkey and other programs on the same computer** reach it over sACN or Art-Net.
- **iPads, phones and lighting desks** reach it over the network, if you allow it.
- **OLA on Linux** finds it as a USB DMX interface.

On macOS there is a menu bar app for it. On Linux and Windows it is a command line program.

[macOS](#macos) · [Linux](#linux) · [Windows](#windows) · [Problems](#problems) · [How it works](#how-it-works) · [Development](#development)

## What has been tested

This is a young project, and there are no ready-made downloads yet.

| | Works in tests | Not tried yet |
|---|---|---|
| **macOS** | Output to a real interface (product 0x005A); receiving DMX from the Lightkey app over sACN | Both together with a real fixture |
| **Linux** | Automated tests with a simulated interface, including OLA | A real interface |
| **Windows** | Building and unit tests | A real interface |

Have you tried one of these? Please [open an issue](https://github.com/JoKeks2023/open-soundswitch-micro/issues)
and say how it went.

## macOS

You need macOS 14 or later, Xcode and [Rust](https://rustup.rs).

```sh
git clone https://github.com/JoKeks2023/open-soundswitch-micro.git
cd open-soundswitch-micro
macos/build.sh
cp -R "build/Micro DMX.app" /Applications/
open "/Applications/Micro DMX.app"
```

1. Click the lamp in the menu bar, then **Install Driver**.
2. Allow it in System Settings when macOS asks.
3. Plug in the interface and quit SoundSwitch.

The driver keeps running in the background, even without the app. In the app you choose who may send
DMX over Art-Net and sACN: nobody, programs on **This Mac**, or everybody on the **Network**.

### Lightkey

1. Choose **Lightkey > Manage Fixtures**.
2. Patch the output universe to **sACN universe 1**. The driver already listens there.
3. If macOS asks, allow Lightkey to use the local network.

The interface does not appear in Lightkey's list of USB interfaces yet. Lightkey looks for serial
ports there, and on macOS only a driver extension can add one. That extension is in progress. It
will run only on Macs registered with the developer account that builds it, until Apple approves it
for distribution.

## Linux

You need [Rust](https://rustup.rs).

```sh
git clone https://github.com/JoKeks2023/open-soundswitch-micro.git
cd open-soundswitch-micro
cargo build --release --manifest-path driver/Cargo.toml
sudo cp driver/target/release/ssmicro /usr/local/bin/
sudo cp linux/ssmicro.service /etc/systemd/system/
sudo systemctl enable --now ssmicro
```

OLA finds the interface as `/dev/ttyUSB-SoundSwitch` within about 20 seconds of plugging it in.

Art-Net and sACN are off. To use them, add for example `--artnet network:0 --sacn local:1` to the
command in the service file.

## Windows

You need [Rust](https://rustup.rs) and the WinUSB driver for the interface. WinUSB comes with the
SoundSwitch software, or you install it with [Zadig](https://zadig.akeo.ie).

```
git clone https://github.com/JoKeks2023/open-soundswitch-micro.git
cd open-soundswitch-micro
cargo build --release --manifest-path driver\Cargo.toml
driver\target\release\ssmicro.exe run --artnet local --sacn local
```

Then select **Art-Net universe 0** or **sACN universe 1** in your lighting software. Windows has no
virtual USB interface, because that would take a signed kernel driver.

## Problems

| | |
|---|---|
| **The interface is not found** | Quit SoundSwitch: only one program can use the interface. Only one interface is supported. |
| **Is it the interface or my software?** | `ssmicro set 1=255` sets channel 1 to full without any other software. Stop the driver first. |
| **Two programs send at once** | The higher sACN priority wins. Otherwise the first one keeps control until it has been silent for 2.5 seconds. |
| **The lights stay on after I quit my software** | The last look is held on purpose. On macOS, click **All Channels Off** in the app. |
| **Is network mode safe?** | Art-Net and sACN have no passwords. Everybody on the network can control the lights. |

`ssmicro help` lists all options. On macOS the program is inside the app, at
`/Applications/Micro DMX.app/Contents/MacOS/ssmicro`.

## How it works

```mermaid
flowchart LR
    A["Lightkey, QLC+, iPad, ..."] -- "sACN or Art-Net" --> D["ssmicro"]
    B["OLA on Linux"] -- "virtual serial port,<br>Enttec DMX USB Pro protocol" --> D
    D -- "USB, 40 frames per second" --> E["DMX Micro Interface"]
    E -- DMX --> F["Fixtures"]
```

`ssmicro` is a normal background program, not a kernel extension. On Linux it needs root to create
the port in `/dev` and to open the interface. In OLA it identifies itself by its own name, with a
manufacturer ID from the ESTA prototype range.

<details>
<summary><b>USB protocol of the interface</b></summary>

<br>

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

</details>

## Development

```sh
cargo test --manifest-path driver/Cargo.toml
cargo build --manifest-path driver/Cargo.toml
python3 tests/end_to_end.py network     # sACN, Art-Net, settings; simulated interface
python3 tests/end_to_end.py sacn        # DMX from an OLA server over sACN; simulated interface
python3 tests/end_to_end.py ola         # through an OLA server; simulated interface
python3 tests/end_to_end.py hardware    # the same with the real one, all channels zero
```

To work on the app without an interface:

```sh
driver/target/debug/ssmicro run --simulate --control /tmp/dmx.sock
MICRODMX_SOCKET=/tmp/dmx.sock "build/Micro DMX.app/Contents/MacOS/MicroDMX"    # in a second terminal
```

## Thanks

The USB packets were first published in
[qlcplus-soundswitch-integration](https://github.com/jloops412/qlcplus-soundswitch-integration)
(Apache 2.0), and [PanoramicData.Dmx](https://github.com/panoramicdata/PanoramicData.Dmx) lists
product 0x005A as working. This is an independent implementation.

## License

[MIT](LICENSE). This project is not made or supported by SoundSwitch or inMusic. SoundSwitch is a
trademark of its owner.
