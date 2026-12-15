#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Signs g1core releases. Runs on the developer's computer.

release.py key                    creates the signing key (once)
release.py make "What is new"     signs the robot build as a release
release.py serve ADDRESS          offers it on this network, for tests

The result is three files in ~/.config/g1fleet/release. Upload exactly these
to the release page. Uploading is never done by this program.
"""
import functools
import hashlib
import http.server
import io
import json
import os
import subprocess
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONF = Path(os.environ.get("G1FLEET_CONFIG", str(Path.home() / ".config/g1fleet")))
KEY, OUT = CONF / "release_key", CONF / "release"
BUILD = Path(os.environ.get("G1CORE_BUILD", str(ROOT / "target-robot/aarch64-unknown-linux-gnu/release")))


def number(v):
    return tuple(int(n) for n in v.split("."))


def key():
    CONF.mkdir(parents=True, exist_ok=True, mode=0o700)
    if not KEY.exists():
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "g1core release signing", "-f", str(KEY)], check=True)
    (CONF / "release-signers").write_text("g1core-release " + KEY.with_suffix(".pub").read_text())
    print("robots need", CONF / "release-signers")


def make(notes):
    cargo = (ROOT / "Cargo.toml").read_text()
    version = os.environ.get("G1CORE_VERSION") or cargo.split('version = "')[1].split('"')[0]
    last = OUT / "release.json"
    if last.exists() and number(version) <= number(json.loads(last.read_text())["version"]):
        sys.exit("version {} was released already; raise it in Cargo.toml".format(version))
    data = {n: (BUILD / n).read_bytes() for n in ("g1core", "g1ctl")}
    if version.encode() not in data["g1core"]:
        sys.exit("the build is not version {}; build it first".format(version))
    data["announce.sh"] = (ROOT / "deploy/announce.sh").read_bytes()
    data["g1core_update.py"] = Path(os.environ.get("G1CORE_UPDATER", str(ROOT / "update/g1core_update.py"))).read_bytes()
    manifest = json.dumps({"product": "g1core", "version": version, "notes": notes,
                           "sha256": {n: hashlib.sha256(d).hexdigest() for n, d in data.items()}}).encode()
    sig = subprocess.run(["ssh-keygen", "-Y", "sign", "-f", str(KEY), "-n", "g1core"], input=manifest,
                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True).stdout
    OUT.mkdir(exist_ok=True)
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w") as t:
        for name, d in {"release.json": manifest, "release.json.sig": sig, **data}.items():
            info = tarfile.TarInfo(name)
            info.size = len(d)
            t.addfile(info, io.BytesIO(d))
    for name, d in (("g1core-robot.tar", buf.getvalue()), ("release.json.sig", sig), ("release.json", manifest)):
        (OUT / name).write_bytes(d)
    print("release {} is in {}".format(version, OUT))


def serve(address, port=8790):
    h = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(OUT))
    print("http://{}:{}".format(address, port), flush=True)
    http.server.ThreadingHTTPServer((address, port), h).serve_forever()


if __name__ == "__main__":
    a = sys.argv[1:]
    if a == ["key"]:
        key()
    elif len(a) == 2 and a[0] == "make":
        make(a[1])
    elif len(a) == 2 and a[0] == "serve":
        serve(a[1])
    else:
        sys.exit(__doc__)
