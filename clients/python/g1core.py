# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Live data of a Unitree G1.

Once, with the link the robot's owner gave you:

    python3 -m g1core pair "g1core://...:8743/?code=...&cert=..."

Then:

    from g1core import Robot

    robot = Robot("Robo")                 # or Robot() on the robot itself
    for msg in robot.subscribe(joints=20, battery=1):
        if msg.fresh:
            print(msg.topic, msg.data)

You always receive the newest value. If your program is slower than the
robot, values in between are skipped; ``seq`` shows how many.

``fresh`` tells whether the value may be treated as current. Check it before
you act on the data.
"""
import atexit
import hashlib
import http.client
import json
import os
import ssl
import sys
import threading
import time
from pathlib import Path
from typing import Any, Dict, Iterator, List, NamedTuple, Optional, Set
from urllib.parse import parse_qs, urlencode, urlsplit



# Subscriptions still in use when the program ends. They must be closed while
# Python's threads still run; later, closing would wait for them forever.
_open: Set[Any] = set()


@atexit.register
def _close_all() -> None:
    for ws in list(_open):
        ws.close()


class Message(NamedTuple):
    topic: str
    #: Counts up by one per value; 0 if there is none yet.
    seq: int
    #: Robot clock when the value arrived, in ns since 1970. May be wrong.
    t_ns: Optional[int]
    #: Age of the value when you received this message, including the way to you.
    age_ms: Optional[float]
    #: False if the value is too old to be current, or missing.
    fresh: bool
    #: None if the robot has not sent this topic yet.
    data: Any


class Picture(NamedTuple):
    #: JPEG data; save it to a file, or decode it with OpenCV or Pillow.
    jpeg: bytes
    seq: int
    #: Robot clock when the picture was fetched, in ns since 1970.
    t_ns: int
    #: Age when you received it. Before g1core 0.5.3 on the robot: without the way to you.
    age_ms: float


class LoginError(Exception):
    """No access, or no longer."""


def _store() -> Path:
    base = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    return Path(base) / "g1core" / "robots.json"


def _load() -> Dict[str, Dict[str, str]]:
    try:
        return json.loads(_store().read_text())
    except FileNotFoundError:
        return {}


def _save(robots: Dict[str, Dict[str, str]]) -> None:
    path = _store()
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".new")
    if tmp.exists():
        tmp.unlink()
    # The file holds your keys to the robots, so only you may read it.
    with os.fdopen(os.open(str(tmp), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as f:
        json.dump(robots, f, indent=2)
    tmp.replace(path)


def _context(cert_pem: Optional[str]) -> ssl.SSLContext:
    """Trusts exactly one certificate: the robot's own."""
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    # The address of a robot changes; its certificate does not.
    ctx.check_hostname = False
    if cert_pem is None:
        ctx.verify_mode = ssl.CERT_NONE
    else:
        ctx.load_verify_locations(cadata=cert_pem)
    return ctx


def pair(link: str, timeout: float = 10.0) -> str:
    """Uses a one-time link and remembers the access. Returns the robot's name."""
    url = urlsplit(link.strip())
    extra = parse_qs(url.query)
    if url.scheme != "g1core" or not url.port or "code" not in extra or "cert" not in extra:
        raise ValueError("this is not a complete pairing link")
    # First only look at the certificate. Nothing is sent before it is known
    # to be the one named in the link.
    probe = http.client.HTTPSConnection(url.hostname, url.port, timeout=timeout, context=_context(None))
    try:
        probe.connect()
        der = probe.sock.getpeercert(binary_form=True) or b""
    finally:
        probe.close()
    if hashlib.sha256(der).hexdigest() != extra["cert"][0].lower():
        raise LoginError("another computer answered instead of the robot; nothing was sent")
    cert = ssl.DER_cert_to_PEM_cert(der)
    address = "https://{}:{}".format(url.hostname, url.port)
    robot = Robot(address, timeout, _cert=cert)
    answer = robot._call("POST", "/v1/pair", {"code": extra["code"][0]})
    robots = _load()
    name = answer["robot"]
    if name in robots and robots[name]["robot_id"] != answer["robot_id"]:
        name = "{} {}".format(name, answer["robot_id"][:4])
    robots[name] = {
        "url": address, "token": answer["token"], "cert": cert, "robot_id": answer["robot_id"],
    }
    _save(robots)
    return name


class Robot:
    """A robot by its name after pairing, or by address on the same computer.

    If a paired robot has a new address, give it as ``address``.
    """

    def __init__(
        self,
        robot: str = "http://localhost:8700",
        timeout: float = 5.0,
        address: Optional[str] = None,
        _cert: Optional[str] = None,
    ):
        self.timeout = timeout
        self._limits: Dict[str, float] = {}
        self._headers: Dict[str, str] = {}
        if "://" not in robot:
            known = _load()
            if robot not in known:
                raise LoginError("{!r} is not paired; known: {}".format(robot, ", ".join(known) or "none"))
            entry = known[robot]
            robot, _cert = address or entry["url"], entry["cert"]
            self._headers["Authorization"] = "Bearer " + entry["token"]
        self.url = robot.rstrip("/")
        parts = urlsplit(self.url)
        if parts.scheme not in ("http", "https") or not parts.hostname:
            raise ValueError("wrong address: " + self.url)
        if parts.scheme == "https" and _cert is None:
            raise LoginError("pair this robot first: python3 -m g1core pair LINK")
        if parts.scheme == "http" and self._headers:
            raise ValueError("a paired robot needs an https address")
        self._host, self._port = parts.hostname, parts.port
        self._tls = _context(_cert) if parts.scheme == "https" else None

    def _call(self, method: str, path: str, body: Any = None) -> Any:
        if self._tls:
            c = http.client.HTTPSConnection(self._host, self._port, timeout=self.timeout, context=self._tls)
        else:
            c = http.client.HTTPConnection(self._host, self._port, timeout=self.timeout)
        try:
            headers = dict(self._headers)
            if body is not None:
                headers["Content-Type"] = "application/json"
            c.request(method, path, None if body is None else json.dumps(body), headers)
            r = c.getresponse()
            data = r.read()
        finally:
            c.close()
        answer = json.loads(data) if data else {}
        if r.status in (401, 403):
            raise LoginError(answer.get("message", "no access"))
        if r.status != 200:
            raise ValueError(answer.get("message", "error {}".format(r.status)))
        return answer

    def _get(self, path: str) -> Any:
        return self._call("GET", path)

    def info(self) -> Dict[str, Any]:
        """Name, identity and joint names."""
        return self._get("/v1/info")

    def topics(self) -> List[Dict[str, Any]]:
        """All topics with description and JSON schema."""
        return self._get("/v1/topics")

    def get(self, topic: str) -> Message:
        """The latest value of one topic."""
        self._load_limits()  # first, because this takes time, too
        start = time.monotonic()
        m = self._get("/v1/topics/" + topic)
        return self._message(m, (time.monotonic() - start) * 1e3)

    def _load_limits(self) -> None:
        if not self._limits:
            self._limits = {t["name"]: t["stale_after_ms"] for t in self.topics()}

    def _message(self, m: Dict[str, Any], delay_ms: float) -> Message:
        age = None if m["age_ms"] is None else m["age_ms"] + max(0.0, delay_ms)
        fresh = age is not None and age <= self._limits[m["topic"]]
        return Message(m["topic"], m["seq"], m["t_ns"], age, fresh, m["data"])

    def _offset_ms(self) -> float:
        """Our clock minus the agent's; never too large, so delays are never underrated."""
        start = time.monotonic()
        return start * 1e3 - self.info()["now_ms"]

    def _open(self, path: str) -> Any:
        kind = http.client.HTTPSConnection if self._tls else http.client.HTTPConnection
        extra = {"context": self._tls} if self._tls else {}
        c = kind(self._host, self._port, timeout=self.timeout, **extra)
        try:
            c.request("GET", path, None, self._headers)
            r = c.getresponse()
            if r.status != 200:
                message = json.loads(r.read()).get("message", "error {}".format(r.status))
                raise (LoginError if r.status in (401, 403) else ConnectionError)(message)
        except BaseException:
            c.close()
            raise
        return c, r

    def cameras(self) -> List[Dict[str, str]]:
        """The cameras that are plugged in now, each with ``id`` and ``name``."""
        return self._call("GET", "/v1/cameras")

    def picture(self, camera: str = "head") -> Picture:
        """The current picture of a camera; ``cameras()`` lists them."""
        offset = self._offset_ms()
        c, r = self._open("/v1/camera.jpg" + ("" if camera == "head" else "?" + urlencode({"camera": camera})))
        try:
            return _picture(r.read(), r.headers, offset)
        finally:
            c.close()

    def pictures(self, fps: float = 5.0, camera: str = "head") -> Iterator[Picture]:
        """Yields pictures, at most ``fps`` (up to 15) per second.

        A slow program gets fewer pictures. Some can still be on the way, so
        for long calculations ask for a low ``fps`` or use ``picture()``.
        """
        wish: Dict[str, Any] = {"fps": fps}
        if camera != "head":
            wish["camera"] = camera
        offset, measured = self._offset_ms(), time.monotonic()
        c, r = self._open("/v1/camera.mjpeg?" + urlencode(wish))
        try:
            while True:
                head: Dict[str, str] = {}
                line = r.readline()
                while line.strip() == b"" or line.startswith(b"--"):
                    if not line:
                        raise ConnectionError("the camera stream ended")
                    line = r.readline()
                while line.strip():
                    key, _, value = line.decode("ascii").partition(":")
                    head[key.strip()] = value.strip()
                    line = r.readline()
                size = int(head["Content-Length"])
                data = r.read(size)
                if len(data) != size:
                    raise ConnectionError("the camera stream ended")
                yield _picture(data, head, offset)
                if time.monotonic() - measured > 60:
                    offset, measured = self._offset_ms(), time.monotonic()
        finally:
            c.close()

    def report_hand(self, side: str, kind: str, closed_pct: Optional[int] = None, **more: Any) -> None:
        """For adapters: tells g1core what a hand does that it cannot read itself.

        Works only on the robot's own computer. Send at least twice a second;
        after one second without a report the hand counts as silent.
        ``more``: grip ("open", "closed", "blocked", "between", "unknown"),
        temperature_c, fault (text), extra (any JSON value).
        """
        self._call("POST", "/v1/hands/" + side, dict(more, kind=kind, closed_pct=closed_pct))

    def subscribe(self, **hz: float) -> Iterator[Message]:
        """Yields messages; arguments are topic=highest rate per second.

        Raises ValueError for a wrong topic or rate, and ConnectionError when
        the connection is lost.
        """
        # Only needed here, so that adapters run on a robot without extra packages.
        from websockets.sync.client import connect

        state = threading.Condition()
        latest: Dict[str, Dict[str, Any]] = {}
        end: List[Exception] = []
        self._load_limits()
        offset = [self._offset_ms()]

        # A thread empties the connection all the time. Otherwise a slow
        # program would work through a queue of ever older messages.
        def read() -> None:
            measured = time.monotonic()
            try:
                for text in ws:
                    m = json.loads(text)
                    if "error" in m:
                        raise ValueError(m["message"])
                    with state:
                        latest[m["topic"]] = m
                        state.notify()
                    if time.monotonic() - measured > 60:
                        offset[0], measured = self._offset_ms(), time.monotonic()
                raise ConnectionError("g1core closed the connection")
            except Exception as e:
                with state:
                    end.append(e if isinstance(e, ValueError) else ConnectionError(str(e)))
                    state.notify()

        with connect(
            "ws" + self.url[4:] + "/v1/ws",
            open_timeout=self.timeout,
            close_timeout=1,
            additional_headers=self._headers,
            **({"ssl": self._tls} if self._tls else {}),
        ) as ws:
            ws.send(json.dumps({"subscribe": hz}))
            threading.Thread(target=read, name="g1core", daemon=True).start()
            _open.add(ws)
            try:
                while True:
                    with state:
                        while not latest and not end:
                            state.wait()
                        if end:
                            raise end[0]
                        # Longest waiting topic first, so that none is starved.
                        m = latest.pop(next(iter(latest)))
                    yield self._message(m, time.monotonic() * 1e3 - m["sent_ms"] - offset[0])
            finally:
                _open.discard(ws)


def _picture(data: bytes, head: Any, offset_ms: float) -> Picture:
    age = float(head["X-Age-Ms"])
    if "X-Sent-Ms" in head:
        age += max(0.0, time.monotonic() * 1e3 - float(head["X-Sent-Ms"]) - offset_ms)
    return Picture(data, int(head["X-Seq"]), int(head["X-Time-Ns"]), age)


def _main(args: List[str]) -> int:
    if len(args) == 2 and args[0] == "pair":
        try:
            name = pair(args[1])
        except (LoginError, ValueError, OSError) as e:
            print("Pairing failed: {}".format(e), file=sys.stderr)
            return 1
        print("Paired. Use it with: Robot({!r})".format(name))
        return 0
    if args == ["list"]:
        for name, r in _load().items():
            print("{}  {}".format(name, r["url"]))
        return 0
    print('usage: python3 -m g1core pair "LINK" | list', file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(_main(sys.argv[1:]))
