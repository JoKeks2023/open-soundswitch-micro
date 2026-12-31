#!/usr/bin/env python3
"""End-to-end checks of the driver.

  end_to_end.py network   sACN, Art-Net, discovery and settings with a simulated interface
  end_to_end.py sacn      DMX from an OLA server over sACN on this computer, like from Lightkey
  end_to_end.py ola       DMX through an OLA server, such as the one that comes with Lightkey
  end_to_end.py hardware  the same with the real interface; all channels stay at zero
  end_to_end.py extension the ports of the macOS driver extension, then "ola" through them; needs the
                          extension, an unplugged interface and no running lighting software

Neither needs root nor touches the settings of installed lighting software.
Do not run "ola" and "hardware" at the same time: OLA locks ports by name.
"""
import json, os, re, shutil, socket, struct, subprocess, sys, tempfile, time

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
DRIVER = os.environ.get("SSMICRO", ROOT + "/driver/target/debug/ssmicro")
OLAD = shutil.which("olad") or "/Library/OLA/0.10.8/bin/olad"
RPC_PORT = 19010 + os.getpid() % 500
PORT_NAME = ("cu.usbserial-" if sys.platform == "darwin" else "ttyUSB-") + "SoundSwitch"
PATTERN = bytes((i * 7 + 1) & 255 for i in range(512))


def wait_for(what, condition, seconds=8):
    end = time.time() + seconds
    while time.time() < end:
        result = condition()
        if result:
            return result
        time.sleep(0.05)
    sys.exit(f"FAILED: {what}")


class Driver:
    def __init__(self, folder, *options):
        # Unix socket paths have a length limit of about 100 bytes, so keep this one short.
        self.control = f"/tmp/ssmicro-test-{os.getpid()}.sock"
        self.log = open(folder + "/driver.log", "w")
        self.process = subprocess.Popen([DRIVER, "run", "--control", self.control, *options],
                                        stdout=self.log, stderr=self.log)
        wait_for("driver does not start", lambda: os.path.exists(self.control))

    def ask(self, **command):
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(self.control)
            s.sendall(json.dumps(command).encode() + b"\n")
            return json.loads(s.makefile().readline())

    def levels(self):
        return bytes(self.ask(cmd="levels")["levels"])

    def stop(self):
        self.process.terminate()
        if self.process.wait(5) != 0:
            sys.exit("FAILED: driver did not exit cleanly")
        if os.path.exists(self.control):
            sys.exit("FAILED: control socket was left behind")


# --- network -----------------------------------------------------------------------------------

def sacn(universe, slots, cid=b"A" * 16, priority=100, options=0):
    count = len(slots) + 1
    flags = lambda length: struct.pack(">H", 0x7000 | length)
    return (b"\0\x10\0\0ASC-E1.17\0\0\0" + flags(109 + count) + b"\0\0\0\4" + cid
            + flags(87 + count) + b"\0\0\0\2" + b"Test".ljust(64, b"\0") + bytes([priority, 0, 0, 0, options])
            + struct.pack(">H", universe) + flags(10 + count) + b"\2\xa1\0\0\0\1" + struct.pack(">H", count)
            + b"\0" + slots)


def artnet(universe, slots):
    return b"Art-Net\0\0\x50\0\x0e\0\0" + struct.pack("<H", universe) + struct.pack(">H", len(slots)) + slots


def lan_address():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 9))  # sends nothing
            return s.getsockname()[0]
        except OSError:
            return "127.0.0.1"


def test_network(folder):
    config_file = folder + "/config.json"
    driver = Driver(folder, "--simulate", "--no-serial", "--config", config_file)
    out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    if lan_address() == "127.0.0.1" or os.environ.get("CI") and sys.platform == "darwin":
        # No usable network: send multicast over the loopback interface.
        out.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton("127.0.0.1"))

    def sends(packet, *address):
        out.sendto(packet, address)
        time.sleep(0.02)

    def arrives(what, packet, address, slots=PATTERN):
        wait_for(what, lambda: (sends(packet, *address), driver.levels() == slots)[1], 4)
        print("ok:", what)

    def configure(sacn_mode="off", sacn_universe=1, artnet_mode="off", artnet_universe=0):
        answer = driver.ask(cmd="set", config={"sacn": {"mode": sacn_mode, "universe": sacn_universe},
                                               "artnet": {"mode": artnet_mode, "universe": artnet_universe}})
        if "error" in answer:
            sys.exit(f"FAILED: {answer}")
        time.sleep(0.6)
        driver.ask(cmd="blackout")

    configure()
    for _ in range(10):
        sends(sacn(1, PATTERN), "127.0.0.1", 5568)
    if any(driver.levels()):
        sys.exit("FAILED: received although everything is off")
    print("ok: nothing is received when switched off")

    configure(sacn_mode="local", sacn_universe=3)
    arrives("sACN unicast from this computer", sacn(3, PATTERN), ("127.0.0.1", 5568))
    source = driver.ask(cmd="status")["source"]
    if (source["kind"], source["name"]) != ("sacn", "Test"):
        sys.exit(f"FAILED: wrong source {source}")
    for _ in range(10):
        sends(sacn(3, b"\1" * 512, cid=b"B" * 16), "127.0.0.1", 5568)
        sends(sacn(4, b"\2" * 512, cid=b"A" * 16), "127.0.0.1", 5568)
    if driver.levels() != PATTERN:
        sys.exit("FAILED: a second source or another universe interfered")
    print("ok: second source and other universe are ignored")
    arrives("higher priority takes over", sacn(3, b"\3" * 512, cid=b"B" * 16, priority=150),
            ("127.0.0.1", 5568), b"\3" * 512)

    configure(sacn_mode="network", sacn_universe=258)
    arrives("sACN multicast", sacn(258, PATTERN), ("239.255.1.2", 5568))

    configure(artnet_mode="local", artnet_universe=258)
    arrives("Art-Net from this computer", artnet(258, PATTERN), ("127.0.0.1", 6454))
    driver.ask(cmd="blackout")
    arrives("Art-Net to the address of this computer", artnet(258, PATTERN), (lan_address(), 6454))

    # The answer to a poll goes to port 6454, so ask from an address on which that is still free.
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as controller:
        controller.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        controller.bind(("127.0.0.1", 6454))
        controller.settimeout(2)
        controller.sendto(b"Art-Net\0\0\x20\0\x0e\0\0", (lan_address(), 6454))
        try:
            reply = controller.recv(1024)
            assert len(reply) == 239 and reply[18:20] == b"\1\0" and reply[190] == 2, reply
            print("ok: Art-Net discovery")
        except socket.timeout:
            sys.exit("FAILED: no answer to ArtPoll")

    if "error" not in driver.ask(cmd="set", config={"sacn": {"mode": "off", "universe": 0},
                                                    "artnet": {"mode": "off", "universe": 0}}):
        sys.exit("FAILED: invalid universe accepted")
    driver.stop()
    driver = Driver(folder, "--simulate", "--no-serial", "--config", config_file)
    saved = driver.ask(cmd="status")["config"]["artnet"]
    if saved != {"mode": "local", "universe": 258}:
        sys.exit(f"FAILED: settings were not saved: {saved}")
    print("ok: settings survive a restart")
    driver.stop()


# --- OLA ---------------------------------------------------------------------------------------

def varint(n):
    out = b""
    while n > 127:
        out, n = out + bytes([n & 127 | 128]), n >> 7
    return out + bytes([n])


def num(field, value): return varint(field << 3) + varint(value)
def blob(field, value): return varint(field << 3 | 2) + varint(len(value)) + value


def call(sock, call_id, method, payload, stream=False):
    message = num(1, 10 if stream else 1) + num(2, call_id) + blob(3, method.encode()) + blob(4, payload)
    sock.sendall(struct.pack("=I", 1 << 28 | len(message)) + message)
    if not stream:
        size = struct.unpack("=I", sock.recv(4, socket.MSG_WAITALL))[0] & 0x0FFFFFFF
        sock.recv(size, socket.MSG_WAITALL)


def write_ola_config(folder):
    config = folder + "/conf"
    os.mkdir(config)
    for plugin in ("artnet dummy e131 espnet ftdidmx gpio karate kinet milinst nanoleaf opendmx openpixelcontrol osc "
                   "pathport renard sandnet shownet spi stageprofi usbdmx uartdmx").split():
        open(f"{config}/ola-{plugin}.conf", "w").write("enabled = false\n")
    open(f"{config}/ola-usbserial.conf", "w").write("enabled = false\n")
    return config


def test_sacn(folder):
    config = write_ola_config(folder)
    # The settings that Lightkey 6.2 writes.
    open(f"{config}/ola-e131.conf", "w").write(
        "enabled = true\nrevision = 0.46\ninput_ports = 5\noutput_ports = 32\ndscp = 0\nip = \n"
        "draft_discovery = false\nprepend_hostname = false\nignore_preview = false\n")
    driver = Driver(folder, "--simulate", "--no-serial", "--sacn", "local:1")
    log_path = folder + "/olad.log"
    with open(log_path, "w") as log:
        server = subprocess.Popen([OLAD, "-c", config, "-l", "3", "-r", str(RPC_PORT), "--no-http"],
                                  stdout=log, stderr=log)
    try:
        wait_for("OLA does not start", lambda: "Installed device: E1.31" in open(log_path).read())
        sock = socket.create_connection(("127.0.0.1", RPC_PORT), 3)
        call(sock, 1, "PatchPort", num(1, 1) + num(2, 1) + num(3, 0) + num(4, 1) + num(5, 1))
        for i in range(120):
            call(sock, i + 2, "StreamDmxData", num(1, 1) + blob(2, PATTERN), stream=True)
            time.sleep(0.025)
        status = driver.ask(cmd="status")
        if driver.levels() != PATTERN or status["frames_received"] < 80:
            sys.exit(f"FAILED: DMX did not arrive correctly: {status}")
        print(f"ok: {status['frames_received']} frames from {status['source']}")
    finally:
        server.terminate()
        server.wait(5)
    driver.stop()


def test_extension():
    """Bytes sent into one port come out of the other one."""
    import fcntl, select, termios, tty

    def open_port(name):
        port = os.open("/dev/" + name, os.O_RDWR | os.O_NONBLOCK | os.O_NOCTTY)
        fcntl.ioctl(port, termios.TIOCEXCL)
        tty.setraw(port)
        settings = termios.tcgetattr(port)
        settings[2] |= termios.CLOCAL | termios.CREAD
        termios.tcsetattr(port, termios.TCSANOW, settings)
        return port

    def carrier(port):
        return bool(struct.unpack("I", fcntl.ioctl(port, termios.TIOCMGET, bytes(4)))[0] & termios.TIOCM_CAR)

    def transfer(source, target, data):
        received, sent, end = bytearray(), 0, time.time() + 15
        while len(received) < len(data) and time.time() < end:
            readable, writable, _ = select.select([target], [source] if sent < len(data) else [], [], 0.5)
            if writable:
                sent += os.write(source, data[sent:sent + 4096])
            if readable:
                received += os.read(target, 65536)
        if received != data:
            sys.exit(f"FAILED: sent {len(data)} bytes, received {len(received)}, equal: {data.startswith(received)}")

    driver_end = open_port("cu.microdmx")
    wait_for("carrier without a program at the other end", lambda: not carrier(driver_end), 2)
    for attempt in (1, 2):
        software_end = open_port(PORT_NAME)
        wait_for("no carrier although a program opened the port", lambda: carrier(driver_end), 2)
        for size in (1, 5, 518, 5180, 300_000):
            transfer(software_end, driver_end, os.urandom(size))
            transfer(driver_end, software_end, os.urandom(size))
        os.close(software_end)
        wait_for("carrier although the program closed the port", lambda: not carrier(driver_end), 2)
        print(f"ok: round {attempt}, both directions")
    os.close(driver_end)


def test_ola(folder, options, slots, seconds, port_folder=None):
    config = write_ola_config(folder)
    open(f"{config}/ola-usbserial.conf", "w").write(
        f"device_dir = {port_folder or folder}\ndevice_prefix = {PORT_NAME[:-11]}\nenabled = true\npro_fps_limit = 190\n")
    port = f"{port_folder or folder}/{PORT_NAME}"
    driver = Driver(folder, "--serial", port, "--sacn", "off", *options)
    # olad scans at launch and then only every 20 s, so the port has to exist first.
    wait_for("no port, is the interface plugged in?", lambda: os.path.lexists(port))
    for attempt in (1, 2):  # the second round is "the lighting software was restarted"
        log_path = f"{folder}/olad{attempt}.log"
        with open(log_path, "w") as log:
            server = subprocess.Popen([OLAD, "-c", config, "-l", "3", "-r", str(RPC_PORT), "--no-http"],
                                      stdout=log, stderr=log)
        try:
            name = wait_for("OLA did not find the interface",
                            lambda: re.search(r"Installed device: (.*):", open(log_path).read()))
            sock = socket.create_connection(("127.0.0.1", RPC_PORT), 3)
            call(sock, 1, "PatchPort", num(1, 1) + num(2, 1) + num(3, 0) + num(4, 1) + num(5, 1))
            before, start = driver.ask(cmd="status"), time.time()
            for i in range(seconds * 40):
                call(sock, i + 2, "StreamDmxData", num(1, 1) + blob(2, slots), stream=True)
                time.sleep(0.025)
            after, elapsed = driver.ask(cmd="status"), time.time() - start
            sock.close()
        finally:
            server.terminate()
            server.wait(5)
        received, sent = ((after[k] - before[k]) / elapsed for k in ("frames_received", "frames_sent"))
        print(f"ok: round {attempt}, '{name.group(1)}', received {received:.0f}/s, sent {sent:.0f}/s")
        if received < 25 or sent < 35 or driver.levels() != slots or after["source"]["kind"] != "serial":
            sys.exit(f"FAILED: DMX did not arrive correctly: {after}")
    driver.stop()
    if not port_folder and os.path.lexists(port):
        sys.exit("FAILED: the port was left behind")


with tempfile.TemporaryDirectory() as folder:
    try:
        match sys.argv[1:]:
            case ["network"]: test_network(folder)
            case ["sacn"]: test_sacn(folder)
            case ["ola"]: test_ola(folder, ["--simulate"], PATTERN, 3)
            case ["extension"]:
                test_extension()
                test_ola(folder, ["--simulate"], PATTERN, 3, "/dev")
            case ["hardware"]: test_ola(folder, [], bytes(512), 4)
            case _: sys.exit(__doc__)
    except SystemExit as error:
        for name in sorted(os.listdir(folder)) if error.code else []:
            if name.endswith(".log"):
                print(f"--- {name}\n" + open(f"{folder}/{name}").read()[-3000:])
        raise
    finally:
        subprocess.run(["pkill", "-P", str(os.getpid())])
print("OK")
