// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
import { StrictMode, useEffect, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { pair, useRobot, type Data, type Get, type Info, type Level, type Live, type Recording } from "./api";
import "./style.css";

const DEG = 180 / Math.PI;
const GROUPS: [string, number, number][] = [
  ["Left leg", 0, 6], ["Right leg", 6, 12], ["Waist", 12, 15], ["Left arm", 15, 22], ["Right arm", 22, 29],
];
const ICON: Record<Level, string> = { ok: "✓", unknown: "?", warning: "!", critical: "✕" };

const num = (v: number | null | undefined, digits = 0) =>
  v == null || !Number.isFinite(v) ? "–" : (Math.abs(v) < 0.5 * 10 ** -digits ? 0 : v).toFixed(digits);
const age = (ms: number) => (!Number.isFinite(ms) ? "age unknown" : ms < 60_000 ? `${Math.round(ms / 1000)} s` : `${Math.round(ms / 60_000)} min`);
const label = (joint: string) => joint.replace(/^(left|right)_/, "").replaceAll("_", " ");

function Card({ title, live, children, wide }: { title: string; live?: Live<unknown> | null; children: ReactNode; wide?: boolean }) {
  const old = live && !live.fresh;
  return (
    <section className={`card${wide ? " wide" : ""}${old ? " old" : ""}`}>
      <h2>{title}{old && <span className="age">old data, {age(live.ageMs)}</span>}</h2>
      {live === null ? <p className="muted">No data</p> : children}
    </section>
  );
}

function Badge({ level, text }: { level: Level; text: string }) {
  return <span className="badge"><i className={`dot ${level}`} aria-hidden>{ICON[level]}</i>{text}</span>;
}

function Alerts({ health }: { health: Live<Data["health"]> | null }) {
  if (!health) return <Card title="Alerts" live={null} wide>{null}</Card>;
  const { alerts } = health.data;
  return (
    <Card title="Alerts" live={health} wide>
      {alerts.length === 0 ? <Badge level="ok" text="No alerts" /> : (
        <ul className="alerts" role="alert">
          {alerts.map((a) => <li key={a.id}><Badge level={a.level} text={a.text} /><span className="muted">for {age(a.for_s * 1000)}</span></li>)}
        </ul>
      )}
    </Card>
  );
}

function Tiles({ get, names }: { get: Get; names: string[] }) {
  const mode = get("mode"), battery = get("battery"), motors = get("motors"), imu = get("imu");
  const b = battery?.data;
  let hot = -1;
  motors?.data.temperature_c.forEach((t, i) => {
    if (t != null && (hot < 0 || t > (motors.data.temperature_c[hot] ?? -Infinity))) hot = i;
  });
  return (
    <>
      <Card title="Mode" live={mode}>
        <p className="figure text">{mode?.data.fsm_id == null ? "Unknown" : mode.data.fsm_name}</p>
        <p className="muted">
          {mode?.data.fsm_id != null && <>Mode number {mode.data.fsm_id}</>}
          {mode?.data.motion_service && <> · service “{mode.data.motion_service}”</>}
        </p>
      </Card>
      <Card title="Battery" live={battery}>
        {b && <>
          <p className="figure">{b.charge_pct}<small>%</small></p>
          <div className="meter" role="meter" aria-valuenow={b.charge_pct} aria-valuemin={0} aria-valuemax={100} aria-label="Battery charge">
            <span style={{ width: `${Math.min(100, b.charge_pct)}%` }} />
          </div>
          <p className="muted">{num(b.voltage_v, 1)} V · {num(b.current_a, 1)} A · {b.cycles} cycles · max {b.temperature_c.length ? Math.max(...b.temperature_c) : "–"} °C</p>
        </>}
      </Card>
      <Card title="Hottest motor" live={motors}>
        <p className="figure">{num(motors?.data.temperature_c[hot])}<small>°C</small></p>
        <p className="muted">{(names[hot] ?? "–").replaceAll("_", " ")}</p>
      </Card>
      <Card title="Pelvis tilt" live={imu}>
        <p className="figure">{num(imu && Math.hypot(imu.data.rpy[0], imu.data.rpy[1]) * DEG, 1)}<small>°</small></p>
        <p className="muted">roll {num(imu && imu.data.rpy[0] * DEG, 1)}° · pitch {num(imu && imu.data.rpy[1] * DEG, 1)}°</p>
      </Card>
    </>
  );
}

function Joints({ get, names }: { get: Get; names: string[] }) {
  const joints = get("joints"), motors = get("motors"), health = get("health");
  const hot = (name: string) => health?.fresh ? health.data.alerts.find((a) => a.id === `motor_hot/${name}`)?.level : undefined;
  const j = joints?.data;
  return (
    <Card title="Joints" live={joints} wide>
      <div className="joints">
        {GROUPS.map(([title, from, to]) => (
          <table key={title}>
            <thead><tr><th>{title}</th><th>Angle °</th><th>Speed °/s</th><th>Torque Nm</th><th>Temp °C</th></tr></thead>
            <tbody>
              {names.slice(from, to).map((name, k) => {
                const i = from + k, q = j?.q[i], dq = j?.dq[i];
                return (
                  <tr key={name} className={q == null ? "muted" : undefined}>
                    <th scope="row">{label(name)}</th>
                    {q == null ? <td colSpan={4}>not fitted</td> : <>
                      <td>{num(q * DEG, 1)}</td>
                      <td>{num(dq == null ? null : dq * DEG)}</td>
                      <td>{num(j?.tau[i], 1)}</td>
                      <td>{hot(name) && <i className={`dot small ${hot(name)}`} title="Too hot">{ICON[hot(name)!]}</i>}{motors?.fresh ? num(motors.data.temperature_c[i]) : "–"}</td>
                    </>}
                  </tr>
                );
              })}
            </tbody>
          </table>
        ))}
      </div>
    </Card>
  );
}

interface CameraInfo { id: string; name: string }

function Camera({ state }: { state: Info["camera"] }) {
  const [all, setAll] = useState<CameraInfo[]>([]);
  const [id, setId] = useState("head");
  const [on, setOn] = useState(false);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (state !== "yes") return;
    const load = () => fetch("/v1/cameras").then((r) => (r.ok ? r.json() : [])).then(setAll).catch(() => {});
    load();
    const t = setInterval(load, 10_000);
    return () => clearInterval(t);
  }, [state]);
  const name = all.find((c) => c.id === id)?.name ?? "Camera";
  const twice = (c: CameraInfo) => all.filter((o) => o.name === c.name).length > 1;
  return (
    <Card title="Camera">
      {state === "not_shared" ? <p className="muted">The owner has not shared the camera on this network.</p> : (
        <>
          {all.length > 1 && (
            <p><label>Show <select value={id} onChange={(e) => { setId(e.target.value); setFailed(false); }}>
              {!all.some((c) => c.id === id) && <option value={id}>Unplugged camera</option>}
              {all.map((c) => <option key={c.id} value={c.id}>{twice(c) ? `${c.name} (${c.id})` : c.name}</option>)}
            </select></label></p>
          )}
          {on ? (
            <>
              <img key={id} className="camera" src={`/v1/camera.mjpeg?fps=5&camera=${encodeURIComponent(id)}`} alt={`Live picture: ${name}`} onError={() => { setOn(false); setFailed(true); }} />
              <p><button onClick={() => setOn(false)}>Stop</button> <span className="muted">Live, 5 pictures per second. If it stops moving, start it again.</span></p>
            </>
          ) : (
            <>
              {failed && <p role="alert"><Badge level="critical" text="No picture from this camera" /></p>}
              <p><button onClick={() => { setFailed(false); setOn(true); }}>Show camera</button> <span className="muted">Pictures are not recorded.</span></p>
            </>
          )}
        </>
      )}
    </Card>
  );
}

interface UpdateInfo {
  current: string; possible: boolean; may_start?: boolean; login_port?: number | null;
  available?: { version: string; notes: string } | null;
  state?: "idle" | "running" | "done" | "failed" | null; message?: string | null;
}

/** Tells everybody about a new version; the button works only where one is logged in. */
function Updates() {
  const [u, setU] = useState<UpdateInfo | null>(null);
  const [later, setLater] = useState("");
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const running = busy || u?.state === "running";
  useEffect(() => {
    let first = "";
    const look = async () => {
      try {
        const r = await fetch("/v1/update");
        if (!r.ok) return;
        const n = (await r.json()) as UpdateInfo;
        // A new version brings a new page.
        if (first && first !== n.current) location.reload();
        first = n.current;
        setU(n);
        if (n.state === "failed" || n.state === "done") setBusy(false);
      } catch { /* the robot restarts during an update */ }
    };
    void look();
    const t = window.setInterval(look, running ? 2000 : 30_000);
    return () => window.clearInterval(t);
  }, [running]);
  const send = async (path: string, body?: Blob) => {
    setBusy(true); setProblem("");
    if (u) setU({ ...u, state: "running", message: null });
    try {
      const r = await fetch(path, { method: "POST", body });
      if (!r.ok) throw new Error(((await r.json()) as { message: string }).message);
    } catch (e) { setBusy(false); setProblem(e instanceof Error ? e.message : "The robot does not answer."); }
  };
  if (!u?.possible) return null;
  const a = u.available;
  if (!running && !problem && u.state !== "failed" && (!a || later === a.version) && !u.may_start) return null;
  const file = u.may_start && !running && (
    <details><summary>Install from a file</summary>
      <p className="muted">For a robot without internet: download g1core-robot.tar on your computer and choose it here.</p>
      <input type="file" accept=".tar" aria-label="Release file" onChange={(e) => { const f = e.target.files?.[0]; if (f) void send("/v1/update/file", f); }} />
    </details>
  );
  return (
    <Card title="Update" wide>
      {running ? <p role="status"><b>Updating…</b> This takes about a minute. The page comes back by itself. Please leave the robot switched on.</p> : (
        <>
          {(problem || u.state === "failed") && <p role="alert"><Badge level="warning" text={problem || u.message || "The update did not work"} /></p>}
          {a && later !== a.version ? (
            <>
              <p><b>Version {a.version} is available.</b> This robot has {u.current}.</p>
              {a.notes && <p className="notes">{a.notes}</p>}
              <p>
                {u.may_start ? <button onClick={() => void send("/v1/update")}>Update</button>
                  : u.login_port ? <a className="button" href={`https://${location.hostname}:${u.login_port}/`}>Update…</a> : null}{" "}
                <button className="later" onClick={() => setLater(a.version)}>Later</button>
              </p>
              {!u.may_start && <p className="muted">{u.login_port ? "You need a code from the robot's owner. The first time, your browser warns about the robot's certificate." : "Ask the robot's owner to install it."}</p>}
            </>
          ) : !problem && u.state !== "failed" && <p className="muted">Version {u.current}. No newer version is known.</p>}
        </>
      )}
      {file}
    </Card>
  );
}

const GRIP = {
  open: "Open", closed: "Closed", blocked: "Holding something?", between: "Partly closed", unknown: "Open or closed not known",
};

const KIND: Record<string, string> = { two_motor: "2-motor hand", dex3: "Dex3" };

function Hands({ get }: { get: Get }) {
  const all = get("hands");
  const fingers = { left: get("hand_left"), right: get("hand_right") };
  if (!all || (!all.data.left && !all.data.right)) return <Card title="Hands"><p className="muted">No hand detected</p></Card>;
  return (
    <Card title="Hands" live={all}>
      {(["left", "right"] as const).map((side) => {
        const h = all.data[side];
        const name = side === "left" ? "Left" : "Right";
        if (!h) return <p key={side}><b>{name}</b> <span className="muted">No hand detected</span></p>;
        const f = h.kind === "dex3" ? fingers[side] : null;
        return (
          <p key={side}>
            <b>{name}</b> {GRIP[h.grip]}
            <span className="muted nums">{h.closed_pct != null && ` · ${h.closed_pct} % closed`}{h.temperature_c != null && ` · ${h.temperature_c} °C`} · {KIND[h.kind] ?? h.kind}</span>
            {h.fault && <><br /><Badge level="warning" text={h.fault} /></>}
            {f?.fresh && <><br /><span className="muted nums">Fingers {f.data.q.map((q) => num(q * DEG)).join("  ")} °</span></>}
          </p>
        );
      })}
    </Card>
  );
}

function Services({ get }: { get: Get }) {
  const s = get("services");
  const list = s?.data.services ?? [];
  const count = (v: boolean | null) => list.filter((x) => x.running === v).length;
  return (
    <Card title="Robot services" live={s}>
      <p>{count(true)} running, {count(false)} stopped{count(null) > 0 && `, ${count(null)} unknown`} <span className="muted">(our reading of the robot’s numbers)</span></p>
      <details><summary>Show all</summary>
        <ul className="plain">{[...list].sort((a, b) => b.status - a.status).map((x) => (
          <li key={x.name}><span>{x.name}</span><span className="muted">{x.running == null ? `status ${x.status}` : x.running ? "running" : "stopped"}</span></li>
        ))}</ul>
      </details>
    </Card>
  );
}

function Recordings({ health }: { health: Live<Data["health"]> | null }) {
  const [list, setList] = useState<Recording[]>([]);
  const r = health?.fresh ? health.data.recorder : undefined;
  useEffect(() => {
    let alive = true;
    const load = () => fetch("/v1/flight-records").then((x) => (x.ok ? x.json() : [])).then((l: Recording[]) => { if (alive) setList(l); }).catch(() => {});
    void load();
    const t = window.setInterval(load, 10_000);
    return () => { alive = false; window.clearInterval(t); };
  }, []);
  return (
    <Card title="Flight Records">
      <p>{r?.recording ? `Recording · ${num(r.total_mb, 1)} MB stored` : <span className="muted">{r ? `Not recording${r.note ? `: ${r.note}` : ""}` : "State unknown"}</span>}</p>
      {r && r.dropped > 0 && <p><Badge level="warning" text={`${r.dropped} samples lost`} /></p>}
      <ul className="plain">{list.slice(0, 8).map((x) => (
        <li key={x.name}><a href={`/v1/flight-records/${x.name}`} download>{x.name.replace(".part", "")}</a><span className="muted">{x.active ? "now" : `${num(x.bytes / 1e6, 1)} MB`}</span></li>
      ))}</ul>
    </Card>
  );
}

function Topics({ health }: { health: Live<Data["health"]> | null }) {
  const word = { live: "live", stale: "stopped", never: "none" };
  return (
    <Card title="Data topics" live={health}>
      <table><thead><tr><th>Topic</th><th>State</th><th>Per second</th></tr></thead>
        <tbody>{Object.entries(health?.data.topics ?? {}).map(([name, t]) => (
          <tr key={name} className={t.state === "never" ? "muted" : undefined}>
            <th scope="row"><a href={`/v1/topics/${name}`} target="_blank" rel="noreferrer">{name}</a></th>
            <td>{word[t.state]}</td><td>{t.state === "live" ? (t.hz < 1 ? "< 1" : num(t.hz)) : "–"}</td>
          </tr>
        ))}</tbody>
      </table>
      <p className="muted">This program: {num(health?.data.agent.cpu_pct, 1)}% of one core · {num(health?.data.agent.memory_mb)} MB</p>
    </Card>
  );
}

const SOURCE: Record<Info["source"], string> = {
  robot: "Real robot", simulation: "SIMULATION – not a real robot", replay: "REPLAY – recorded data, not live",
};

function LoginPage() {
  const [code, setCode] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setBusy(true);
    const p = await pair(code);
    if (p === null) location.reload();
    else { setProblem(p); setBusy(false); }
  };
  return (
    <main className="login">
      <section className="card">
        <h1>Connect to this robot</h1>
        <p>This computer has no access yet. Enter the one-time code you were given.</p>
        <p><b>First compare the certificate’s SHA-256 fingerprint</b> with the one you were given. If it is different, this is not the robot: do not enter the code.</p>
        <form onSubmit={(e) => { e.preventDefault(); void submit(); }}>
          <label htmlFor="code">Code</label>
          <input id="code" value={code} onChange={(e) => setCode(e.target.value)} placeholder="XXXX-XXXX-XXXX" autoComplete="off" spellCheck={false} autoFocus />
          <button disabled={busy || code.replace(/[^a-z0-9]/gi, "").length !== 12}>Connect</button>
        </form>
        {problem && <p role="alert"><Badge level="critical" text={problem} /></p>}
        <p className="muted">No code? On the robot, its owner runs <code>g1core pair "your name"</code>. A code works once, for 10 minutes.</p>
      </section>
    </main>
  );
}

function Account({ name }: { name: string }) {
  const leave = async () => {
    await fetch("/v1/logout", { method: "POST" }).catch(() => {});
    location.reload();
  };
  return <span className="tag">{name} <button className="link" onClick={() => void leave()}>Log out</button></span>;
}

function App() {
  const { connected, login, info, get } = useRobot();
  const names = info?.joint_names ?? [];
  const health = get("health");
  const level: Level = !connected ? "critical" : !health ? "unknown" : !health.fresh ? "critical" : health.data.level;
  useEffect(() => { document.title = info ? `${info.name} – g1core` : "g1core"; }, [info]);
  if (login && !login.logged_in) return <LoginPage />;
  return (
    <>
      <header>
        <div><b>g1core</b><h1>{info?.name ?? "Connecting…"}</h1></div>
        <div className="right">
          {info && <span className={info.source === "robot" ? "tag" : "tag strong"}>{SOURCE[info.source]}</span>}
          <span className="tag">Read only</span>
          {login?.client && <Account name={login.client.name} />}
          <Badge level={level} text={!connected ? "No connection" : !health ? "Waiting for data" : !health.fresh ? "Old data" : level === "ok" ? "All good" : level === "unknown" ? "Waiting for data" : level === "warning" ? "Warning" : "Critical"} />
        </div>
      </header>
      {!connected && info && <p className="banner" role="alert">Connection lost. The values below are old. Reconnecting…</p>}
      <main className={connected ? undefined : "offline"}>
        <Updates />
        <Alerts health={health} />
        <Tiles get={get} names={names} />
        <Joints get={get} names={names} />
        <Topics health={health} />
        {info && info.camera !== "no" && <Camera state={info.camera} />}
        <Hands get={get} />
        <Services get={get} />
        <Recordings health={health} />
      </main>
      <footer>Not a safety device: keep the emergency stop and the remote control at hand. · Developed by <a href="https://github.com/haseeb-engr" rel="noreferrer">Muhammad Haseeb</a> (<a href="mailto:muhammad.haseeb@iosb-ina.fraunhofer.de">muhammad.haseeb@iosb-ina.fraunhofer.de</a>) · Powered by Fraunhofer IOSB-INA · Not affiliated with Unitree{info && ` · v${info.version} · ${info.id}`}</footer>
    </>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
