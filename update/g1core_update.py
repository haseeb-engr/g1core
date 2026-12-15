#!/usr/bin/python3
# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Updates g1core on a robot. Runs on the robot, as a user service.

check     looks for a newer release and notes it for the g1core page
install   installs the uploaded file if there is one, else the newest release
selftest  shows that this file can run

Releases come from the address in update.ini:

    [update]
    url = https://example.org/releases/latest/download
    automatic = no

Nothing about the robot is sent there. A release is accepted only with a valid
signature and a higher version, so the address itself needs no trust. If the
new version does not run properly, the previous one is put back.
Needs Python 3.8 and nothing else. It updates g1core, never Unitree's firmware.
"""
import configparser
import fcntl
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import time
import urllib.request
from pathlib import Path

HOME = Path(os.environ.get("G1CORE_HOME", str(Path.home() / "g1core")))
URL = "http://127.0.0.1:{}".format(os.environ.get("G1CORE_PORT", "8700"))
RESTART = os.environ.get("G1CORE_RESTART", "systemctl --user restart g1core").split()
CHECK_S = float(os.environ.get("G1CORE_CHECK_S", "60"))
# A release may replace these and nothing else: no settings, voices or recordings.
ALLOWED = ("g1core", "g1ctl", "g1say", "announce.sh", "g1core_update.py")
MAX_BYTES = 100 * 1000 * 1000
OLD, PENDING, FAILED = HOME / "previous", HOME / "update-pending.json", HOME / "update-failed.json"
STATUS, UPLOAD = HOME / "update-status.json", HOME / "update-upload.tar"


class Refused(Exception):
    pass


def number(version):
    if not isinstance(version, str) or not re.fullmatch(r"\d{1,4}\.\d{1,4}\.\d{1,4}", version):
        raise Refused("not a version number")
    return tuple(int(n) for n in version.split("."))


def ask(path):
    try:
        with urllib.request.urlopen(URL + path, timeout=3) as r:
            return json.load(r)
    except (OSError, ValueError):
        return {}


def running():
    return ask("/v1/info").get("version")


def live():
    return bool(ask("/v1/topics/joints").get("fresh"))


def read(path):
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return {}


def write(path, data, mode=0o644):
    """Survives a power cut: afterwards there is the old or the new file, never half."""
    new = path.with_name(path.name + ".new")
    with open(str(new), "wb") as f:
        f.write(data)
        f.flush()
        os.fsync(f.fileno())
    os.chmod(str(new), mode)
    os.replace(str(new), str(path))
    d = os.open(str(path.parent), os.O_RDONLY)
    os.fsync(d)
    os.close(d)


def restart():
    """Whether it worked shows `healthy`, so that a failure here leads to the way back, too."""
    try:
        subprocess.run(RESTART, check=False, timeout=60, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.SubprocessError) as e:
        print("restart:", e)


def healthy(version, need_live):
    end = time.monotonic() + CHECK_S
    good = 0
    while time.monotonic() < end:
        good = good + 1 if running() == version and (live() or not need_live) else 0
        if good == 5:
            return True
        time.sleep(1)
    return False


def selftest_ok():
    """The next update needs a working updater, so a broken one must not stay."""
    try:
        r = subprocess.run([sys.executable, str(HOME / "g1core_update.py"), "selftest"], check=False,
                           timeout=20, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.SubprocessError):
        return False
    return r.stdout.strip() == b"ok"


def complete(job):
    """False if a power cut or a full disk left only some of the new files."""
    try:
        return all(hashlib.sha256((HOME / n).read_bytes()).hexdigest() == s for n, s in job.get("sums", {}).items())
    except OSError:
        return False


def finish(job):
    """Keeps the new version if it works, otherwise puts the previous one back."""
    if complete(job) and healthy(job["version"], job["need_live"]) and selftest_ok():
        write(HOME / "installed.json", json.dumps({"version": job["version"]}).encode())
        PENDING.unlink()
        return
    for name in job["files"]:
        if name in job["had"]:
            write(HOME / name, (OLD / name).read_bytes(), 0o755)
        elif (HOME / name).exists():
            (HOME / name).unlink()
    write(HOME / "installed.json", json.dumps({"version": job["before"]}).encode())
    write(FAILED, json.dumps({"version": job["version"]}).encode())
    restart()
    back = healthy(job["before"], job["need_live"])
    PENDING.unlink()
    raise Refused("Version {} did not work on this robot. {}".format(
        job["version"], "Version {} is back.".format(job["before"]) if back
        else "Version {} was put back but does not answer either.".format(job["before"])))


def unpack(raw):
    out = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as t:
        for m in t:
            if not m.isfile() or m.name in out or m.name not in ALLOWED + ("release.json", "release.json.sig"):
                raise Refused("unexpected content")
            out[m.name] = t.extractfile(m).read()
    return out


def verify(manifest, signature):
    sig = HOME / "release.json.sig"
    write(sig, signature)
    r = subprocess.run(
        ["ssh-keygen", "-Y", "verify", "-f", str(HOME / "release-signers"), "-I", "g1core-release",
         "-n", "g1core", "-s", str(sig)], check=False,
        input=manifest, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=20)
    sig.unlink()
    if r.returncode != 0:
        raise Refused("The signature is not valid. Nothing was installed.")
    release = json.loads(manifest.decode())
    if release.get("product") != "g1core":
        raise Refused("This is not a g1core release.")
    number(release["version"])
    return release


def settings():
    c = configparser.ConfigParser(interpolation=None)
    c.read(str(HOME / "update.ini"))
    return c["update"] if c.has_section("update") else {}


def fetch(name, limit):
    url = settings().get("url", "").rstrip("/")
    if not url.startswith(("https://", "http://")):
        raise Refused("No address for updates is set.")
    q = urllib.request.Request(url + "/" + name, headers={"User-Agent": "g1core", "Cache-Control": "no-cache"})
    try:
        with urllib.request.urlopen(q, timeout=20) as r:
            data = r.read(limit + 1)
    except OSError as e:
        raise Refused("The update address does not answer ({}).".format(getattr(e, "reason", e)))
    if len(data) > limit:
        raise Refused("The release is too large.")
    return data


def installed():
    return running() or read(HOME / "installed.json").get("version")


def report(**change):
    write(STATUS, json.dumps(dict(read(STATUS), **change)).encode())


def check():
    """Returns the newest release if it is newer than the installed version."""
    release = verify(fetch("release.json", 100000), fetch("release.json.sig", 10000))
    have = installed()
    new = have is None or number(release["version"]) > number(have)
    offer = {"version": release["version"], "notes": str(release.get("notes", ""))[:2000]} if new else None
    report(available=offer, checked_s=int(time.time()))
    return offer


def install():
    uploaded = UPLOAD.exists()
    if uploaded:
        size = UPLOAD.stat().st_size
        raw = UPLOAD.read_bytes() if size <= MAX_BYTES else b""
        UPLOAD.unlink()
    else:
        raw = fetch("g1core-robot.tar", MAX_BYTES)
    try:
        files = unpack(raw)
        release = verify(files.pop("release.json"), files.pop("release.json.sig"))
        sums = {n: hashlib.sha256(d).hexdigest() for n, d in files.items()}
        if sums != release["sha256"] or "g1core" not in files:
            raise Refused("The release is damaged. Nothing was installed.")
    except (tarfile.TarError, KeyError, ValueError, AttributeError, TypeError, EOFError):
        raise Refused("This is not a complete g1core release. Nothing was installed.")
    version, before = release["version"], installed()
    if before is None:
        raise Refused("The installed version is unknown.")
    if number(version) <= number(before):
        raise Refused("Version {} is not newer than {}.".format(version, before))
    job = {"version": version, "before": before, "need_live": live(), "files": sorted(files), "sums": sums,
           "had": [n for n in sorted(files) if (HOME / n).exists()]}
    OLD.mkdir(exist_ok=True)
    for name in job["had"]:
        write(OLD / name, (HOME / name).read_bytes(), 0o755)
    write(PENDING, json.dumps(job).encode())
    try:
        for name in job["files"]:
            write(HOME / name, files[name], 0o755)
        restart()
    except OSError as e:
        print("not all files could be written:", e)
    finish(job)
    report(state="done", message="Version {} is installed.".format(version), available=None)


def main(command):
    os.environ.setdefault("XDG_RUNTIME_DIR", "/run/user/{}".format(os.getuid()))
    with open(str(HOME / "update.lock"), "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            if PENDING.exists():  # the last one was cut off, for example by a power loss
                report(state="running")
                finish(read(PENDING))
                report(state="done", message=None)
            if command == "check":
                offer = check()
                wanted = str(settings().get("automatic", "no")).lower() in ("yes", "true", "1", "on")
                # One that failed here is not tried again without a person.
                if not (offer and wanted and read(FAILED).get("version") != offer["version"]):
                    return
            report(state="running", message=None)
            install()
        except Refused as e:
            if command == "check" and read(STATUS).get("state") != "running":
                print("check:", e)  # no internet is normal; keep what is known
                return
            report(state="failed", message=str(e))
            raise
        except Exception as e:
            report(state="failed", message="The update stopped: {}".format(type(e).__name__))
            raise


if __name__ == "__main__":
    if sys.argv[1:] == ["selftest"]:
        print("ok")
    elif sys.argv[1:] in (["check"], ["install"]):
        try:
            main(sys.argv[1])
        except Refused as e:
            sys.exit(str(e))
    else:
        sys.exit(__doc__)
