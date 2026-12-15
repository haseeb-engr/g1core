#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Installs g1core on a Unitree G1 EDU. Run it on the robot's computer:

    python3 install.py                 asks a few questions, then installs
    python3 install.py --from FOLDER   the same without internet, from downloaded files
    python3 install.py uninstall       removes g1core; keeps settings and recordings
    python3 install.py uninstall --all removes these too

Run it again to repair an installation; settings are kept then.
Everything goes into ~/g1core and ~/.config/systemd/user. It needs no
administrator rights and does not touch the robot's own software.
"""
import argparse
import hashlib
import io
import json
import os
import platform
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request
from pathlib import Path

ADDRESS = "https://github.com/haseeb-engr/g1core/releases/latest/download"
SIGNERS = "g1core-release ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJr8FH/F0H8dLIyW3fjTxWsqIoVXmkM7w9og/Cifbbta g1core release signing\n"
HOME = Path.home() / "g1core"
UNITS = Path.home() / ".config/systemd/user"
LOCAL = "http://127.0.0.1:8700"
MAIN = ("g1core", "g1ctl", "announce.sh", "g1core_update.py")
EXTRAS = ("lib/libddsc.so.0", "lib/libddscxx.so.0", "g1say", "started-male.wav", "started-female.wav",
          "g1core.service", "g1core-announce.service", "g1core-update.service", "g1core-update-check.service",
          "g1core-update-check.timer", "LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt")
SERVICES = [n for n in EXTRAS if n.endswith((".service", ".timer"))]
# What an uninstall without --all leaves behind.
PERSONAL = ("g1core.toml", "update.ini", "data")


class Stop(Exception):
    pass


def run(*command, **more):
    return subprocess.run(command, check=False, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          universal_newlines=True, **more)


def systemctl(*command):
    return run("systemctl", "--user", *command)


# ---------------------------------------------------------------- questions

def choose(question, options, default=1):
    print("\n" + question)
    for i, text in enumerate(options, 1):
        print("  {}  {}".format(i, text))
    while True:
        got = input("Number [{}]: ".format(default)).strip() or str(default)
        if got.isdigit() and 1 <= int(got) <= len(options):
            return int(got)
        print("Please type a number from 1 to {}.".format(len(options)))


def yes(question, default=False):
    while True:
        got = input("\n{} [{}]: ".format(question, "Y/n" if default else "y/N")).strip().lower()
        if got in ("", "y", "yes", "n", "no"):
            return default if not got else got[0] == "y"
        print("Please type y or n.")


def good_name(name):
    return 0 < len(name) <= 40 and name.isprintable()


def addresses():
    """Network interfaces with their IPv4 address."""
    out = {}
    for line in run("ip", "-o", "-4", "addr").stdout.splitlines():
        m = re.match(r"\d+:\s+(\S+)\s+inet\s+([\d.]+)/", line)
        if m:
            out.setdefault(m.group(1), m.group(2))
    return out


def outside(all_addresses):
    """Interfaces that lead to other computers, not to the robot's inside."""
    return [n for n, a in all_addresses.items()
            if not a.startswith(("192.168.123.", "127.", "169.254."))
            and not n.startswith(("br-", "docker", "veth", "virbr"))]


def ask(net):
    host = socket.gethostname()
    default = "G1" if host in ("ubuntu", "localhost") or not good_name(host) else host
    while True:
        name = input("\nName of this robot [{}]: ".format(default)).strip() or default
        if good_name(name):
            break
        print("Please use 1 to 40 normal characters.")
    s = {"name": name, "interface": None, "read": None, "camera": False}
    look = choose("Who may look at the robot's live data? Nobody can move the robot with g1core.", [
        "Only people you give a code to (encrypted)",
        "Everybody in the robot's network, without login",
        "Nobody over the network, only on this computer"])
    if look < 3:
        s["read"] = "paired" if look == 1 else "open"
        names = sorted(outside(net), key=lambda n: not n.startswith("wl")) or ["wlan0"]
        pick = 1
        if len(names) > 1:
            pick = choose("Through which network?", ["{}  {}".format(n, net.get(n, "")) for n in names])
        s["interface"] = names[pick - 1]
    if look == 2:
        s["camera"] = yes("Show them the cameras too? Pictures can show people.")
    s["automatic"] = yes("Install new versions of g1core automatically? Otherwise its page tells you about them.")
    s["voice"] = (None, "male", "female")[choose(
        'Should the robot say "G1 Core started" after switching on?', ["No", "Yes, male voice", "Yes, female voice"]) - 1]
    return s


# ---------------------------------------------------------------- files

def load(source, name, limit):
    if not source.startswith(("https://", "http://")):
        p = Path(source).expanduser() / name
        if not p.is_file():
            raise Stop("{} is missing.".format(p))
        return p.read_bytes()
    try:
        q = urllib.request.Request(source.rstrip("/") + "/" + name, headers={"User-Agent": "g1core"})
        with urllib.request.urlopen(q, timeout=30) as r:
            data = r.read(limit + 1)
    except OSError as e:
        raise Stop("The download does not work ({}).\nWithout internet: download the release files on another computer, copy "
                   "them to the robot and use --from FOLDER.".format(getattr(e, "reason", e)))
    if len(data) > limit:
        raise Stop("{} is too large.".format(name))
    return data


def verify(manifest, signature):
    with tempfile.TemporaryDirectory() as d:
        (Path(d) / "signers").write_text(SIGNERS)
        (Path(d) / "sig").write_bytes(signature)
        r = subprocess.run(["ssh-keygen", "-Y", "verify", "-f", d + "/signers", "-I", "g1core-release", "-n", "g1core",
                            "-s", d + "/sig"], input=manifest, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    if r.returncode != 0:
        raise Stop("The signature of the release is not valid. Nothing was installed.")
    release = json.loads(manifest.decode())
    if release.get("product") != "g1core" or "extras_sha256" not in release:
        raise Stop("This release cannot be installed with this program.")
    return release


def unpack(raw, sums, allowed, also=()):
    """Only files we know, each with the signed checksum."""
    out = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as t:
        for m in t:
            if m.name in also:
                continue
            if not m.isfile() or m.name in out or m.name not in allowed:
                raise Stop("The release has unexpected content. Nothing was installed.")
            out[m.name] = t.extractfile(m).read()
    if {n: hashlib.sha256(d).hexdigest() for n, d in out.items()} != sums:
        raise Stop("The download is damaged. Nothing was installed.")
    return out


def write(path, data, mode=0o644):
    """Replaces the file in one step, also while the old program still runs."""
    path.parent.mkdir(parents=True, exist_ok=True)
    new = path.with_name(path.name + ".new")
    new.write_bytes(data)
    new.chmod(mode)
    os.replace(str(new), str(path))


def settings_file(s):
    # A JSON text is also a TOML text.
    out = ["# Settings of g1core. After a change: systemctl --user restart g1core",
           "name = " + json.dumps(s["name"], ensure_ascii=False),
           "data_dir = " + json.dumps(str(HOME / "data")), ""]
    if s["interface"]:
        out += ["[network]", "interface = " + json.dumps(s["interface"]),
                '# "open": everybody on this network may look. "paired": only people with a code.',
                "read = " + json.dumps(s["read"])]
        if s["read"] == "open":
            out += ["# Whether everybody may also see the cameras.", "camera = " + str(s["camera"]).lower(),
                    "# Encrypted door (port 8743) for people with a code, for example to start an update.",
                    "also_paired = true"]
        out.append("")
    return "\n".join(out + ["[update]", "dir = " + json.dumps(str(HOME)), ""])


# ---------------------------------------------------------------- install

def get(path):
    try:
        with urllib.request.urlopen(LOCAL + path, timeout=3) as r:
            return json.load(r)
    except (OSError, ValueError):
        return {}


def check_computer(net):
    if platform.machine() != "aarch64":
        raise Stop("Run this on the robot's own computer, not on your PC:\n  ssh unitree@<robot's address>")
    if os.geteuid() == 0:
        raise Stop("Please run this as the normal user (unitree), without sudo.")
    inside = [n for n, a in net.items() if a.startswith("192.168.123.")]
    if not inside:
        raise Stop("No connection to the robot's inside (192.168.123.x) was found. Is this the computer of a G1 EDU?")
    if not shutil.which("ssh-keygen") or systemctl("show-environment").returncode != 0:
        raise Stop("This system lacks ssh-keygen or systemd for normal users.")
    if shutil.disk_usage(str(Path.home())).free < 500e6:
        raise Stop("Less than 500 MB of disk space is free.")
    ours = systemctl("is-active", "g1core").stdout.strip() == "active"
    with socket.socket() as s:
        if not ours and s.connect_ex(("127.0.0.1", 8700)) == 0:
            raise Stop("Another program already uses port 8700. Is g1core running by hand? Stop it first.")
    return inside[0]


def number(version):
    return tuple(int(n) for n in version.split("."))


def install(source):
    net = addresses()
    inside = check_computer(net)
    print("g1core shows live data, cameras and alerts of this robot. It cannot move it.")
    print("It is not a safety device: keep the emergency stop at hand.")
    release = verify(load(source, "release.json", 100000), load(source, "release.json.sig", 10000))
    print("\nVersion {}, signature valid.".format(release["version"]))
    # It may be stopped just now, so ask the file, too.
    try:
        written = json.loads((HOME / "installed.json").read_text()).get("version")
    except (OSError, ValueError):
        written = None
    have = max((v for v in (get("/v1/info").get("version"), written) if v), key=number, default=None)
    if have and number(have) > number(release["version"]):
        raise Stop("Version {} is installed already and is newer.".format(have))
    again = (HOME / "g1core.toml").exists()
    if again:
        print("Settings from an earlier installation were found in {} and are kept.".format(HOME))
        s = None
    else:
        s = ask(net)
    print("\nLoading …")
    files = unpack(load(source, "g1core-robot.tar", 100000000), release["sha256"], MAIN, ("release.json", "release.json.sig"))
    files.update(unpack(load(source, "g1core-extras.tar", 100000000), release["extras_sha256"], EXTRAS))

    for name, data in files.items():
        if name in SERVICES:
            write(UNITS / name, data.replace(b" eth0 ", " {} ".format(inside).encode()))
        else:
            write(HOME / name, data, 0o755 if name in MAIN + ("g1say",) else 0o644)
    write(HOME / "release-signers", SIGNERS.encode())
    write(HOME / "install.py", Path(__file__).read_bytes())
    write(HOME / "installed.json", json.dumps({"version": release["version"]}).encode())
    if s:
        if s["voice"]:
            write(HOME / "started.wav", files["started-{}.wav".format(s["voice"])])
        write(HOME / "g1core.toml", settings_file(s).encode())
    if not (HOME / "update.ini").exists():
        write(HOME / "update.ini", "[update]\nurl = {}\n# yes: install new versions without asking\nautomatic = {}\n".format(
            ADDRESS, "yes" if s and s["automatic"] else "no").encode())

    print("Starting …")
    systemctl("daemon-reload")
    units = ["g1core", "g1core-update-check.timer"]
    if (HOME / "started.wav").exists():
        units.append("g1core-announce")
    r = systemctl("enable", *units)
    if r.returncode != 0:
        raise Stop("The services could not be set up:\n" + r.stdout)
    systemctl("restart", "g1core")
    systemctl("start", "g1core-update-check.timer")
    if "g1core-announce" in units:
        systemctl("start", "--no-block", "g1core-announce")
    linger = run("loginctl", "enable-linger").returncode == 0
    report(s, net, linger)


def report(s, net, linger):
    end = time.monotonic() + 30
    live = False
    while not live and time.monotonic() < end:
        time.sleep(1)
        live = bool(get("/v1/topics/joints").get("fresh"))
    info = get("/v1/info")
    if not info:
        raise Stop("g1core does not run. The reason is at the end of {}.".format(HOME / "run.log"))
    print("\n" + "=" * 64)
    print("g1core {} runs on {!r}.".format(info["version"], info["name"]))
    print("Live data arrives from the robot." if live else
          "BUT no live data arrives from the robot yet. Is the robot completely started?")
    if not linger:
        print("\nOne step needs an administrator, so that g1core starts with the robot:\n  sudo loginctl enable-linger " +
              os.environ.get("USER", "unitree"))
    if s and s["read"] == "open":
        print("\nOpen in a browser in the same network:\n  http://{}:8701".format(net.get(s["interface"], "<robot's address>")))
        print("\nTo let a person start updates there, give them a code:")
    elif s and s["read"] == "paired":
        print("\nGive every person a code; it shows what to open:")
    if s and s["read"]:
        print('  cd ~/g1core && ./g1core --config g1core.toml pair "Anna"')
    elif s:
        print("\nOn this computer: http://localhost:8700\nFrom your PC: ssh -L 8700:localhost:8700 unitree@<robot's address>, "
              "then open the same address there.")
    print("\nIn this terminal: ~/g1core/g1ctl status")
    print("Settings: ~/g1core/g1core.toml    Remove: python3 ~/g1core/install.py uninstall")


def uninstall(everything):
    if not HOME.exists():
        raise Stop("g1core is not installed here.")
    if everything and not yes("Delete settings, access codes and all flight records in {} too?".format(HOME)):
        raise Stop("Nothing was removed.")
    for name in SERVICES:
        systemctl("disable", "--now", name)
        if (UNITS / name).exists():
            (UNITS / name).unlink()
    systemctl("daemon-reload")
    if everything:
        shutil.rmtree(str(HOME))
        print("g1core was removed completely.")
        return
    # Only what we put there; the folder may contain other people's files.
    for name in set(MAIN + EXTRAS) - set(SERVICES) | {
            "started.wav", "release-signers", "installed.json", "install.py", "update-status.json", "update-pending.json",
            "update-failed.json", "update-upload.tar", "update.lock", "run.log", "announce.log"}:
        if name not in PERSONAL and (HOME / name).is_file():
            (HOME / name).unlink()
    shutil.rmtree(str(HOME / "previous"), ignore_errors=True)
    if (HOME / "lib").is_dir() and not os.listdir(str(HOME / "lib")):
        (HOME / "lib").rmdir()
    print("g1core was removed. Settings and flight records are still in {}.".format(HOME))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("command", nargs="?", choices=["install", "uninstall"], default="install")
    p.add_argument("--from", dest="source", metavar="FOLDER", default=ADDRESS, help="folder or address with the release files")
    p.add_argument("--all", action="store_true", help="with uninstall: also delete settings and recordings")
    a = p.parse_args()
    os.environ.setdefault("XDG_RUNTIME_DIR", "/run/user/{}".format(os.getuid()))
    try:
        if a.command == "uninstall":
            uninstall(a.all)
        else:
            install(a.source)
    except Stop as e:
        sys.exit("\n" + str(e))
    except (KeyboardInterrupt, EOFError):
        sys.exit("\nStopped.")


if __name__ == "__main__":
    main()
