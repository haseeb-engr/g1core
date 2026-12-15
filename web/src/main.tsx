// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
import { StrictMode, useEffect, useRef, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { pair, useRobot, type Data, type Get, type Info, type Level, type Live, type Recording } from "./api";
import type { Hover, View } from "./robot3d";
import { Connect } from "./connect";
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

function Card({ title, live, children, size = "s3", aside }: { title: string; live?: Live<unknown> | null; children: ReactNode; size?: string; aside?: ReactNode }) {
  const old = live && !live.fresh;
  return (
    <section className={`card ${size}${old ? " old" : ""}`}>
      <h2>{title}{old ? <span className="age">old data, {age(live.ageMs)}</span> : aside}</h2>
      {live === null ? <p className="muted">No data</p> : children}
    </section>
  );
}

function Badge({ level, text }: { level: Level; text: string }) {
  return <span className="badge"><i className={`dot ${level}`} aria-hidden>{ICON[level]}</i>{text}</span>;
}

function Alerts({ health }: { health: Live<Data["health"]> | null }) {
  if (!health) return <Card title="Alerts" live={null} size="s12">{null}</Card>;
  const { alerts } = health.data;
  const worst = alerts.some((a) => a.level === "critical") ? "critical" : alerts.length ? "warning" : "quiet";
  return (
    <section className={`card s12 alarm ${worst}${health.fresh ? "" : " old"}`}>
      {!health.fresh && <h2>Alerts<span className="age">old data, {age(health.ageMs)}</span></h2>}
      {alerts.length === 0 ? <p><Badge level="ok" text="No alerts" /></p> : (
        <ul className="alerts" role="alert">
          {alerts.map((a) => <li key={a.id}><Badge level={a.level} text={a.text} /><span className="muted">for {age(a.for_s * 1000)}</span></li>)}
        </ul>
      )}
    </section>
  );
}

function Tiles({ get }: { get: Get }) {
  const mode = get("mode"), battery = get("battery"), imu = get("imu"), odom = get("odom");
  const b = battery?.data;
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
      <Card title="Pelvis tilt" live={imu}>
        <p className="figure">{num(imu && Math.hypot(imu.data.rpy[0], imu.data.rpy[1]) * DEG, 1)}<small>°</small></p>
        <p className="muted">roll {num(imu && imu.data.rpy[0] * DEG, 1)}° · pitch {num(imu && imu.data.rpy[1] * DEG, 1)}°</p>
      </Card>
      <Card title="Speed" live={odom}>
        <p className="figure">{num(odom && Math.hypot(odom.data.velocity[0], odom.data.velocity[1]), 2)}<small>m/s</small></p>
        <p className="muted">estimated by the robot</p>
      </Card>
    </>
  );
}

/** Where each joint of the robot's left side is in the drawing; the right side is mirrored. */
const LEG: [number, number][] = [[112, 186], [126, 196], [125, 217], [126, 258], [126, 314], [126, 331]];
const ARM: [number, number][] = [[134, 84], [151, 91], [155, 112], [159, 140], [163, 165], [166, 183], [168, 201]];
const mirror = (p: [number, number][]) => p.map(([x, y]): [number, number] => [200 - x, y]);
const PLACES: [number, number][] = [...LEG, ...mirror(LEG), [100, 168], [100, 152], [100, 136], ...ARM, ...mirror(ARM)];
const line = (p: [number, number][]) => p.map((q) => q.join(",")).join(" ");

/** Stands in where the browser cannot draw in 3D. */
function Drawing({ names, t, shown, choose }: { names: string[]; t: (number | null)[]; shown: number; choose: (i: number) => void }) {
  return (
    <svg viewBox="22 6 156 340" role="img" aria-label="The robot's joints, front view">
      <g className="shape">
        <rect x="84" y="14" width="32" height="42" rx="14" />
        <path d="M74 72h52q10 0 9 10l-7 52q-1 8-9 8H81q-8 0-9-8l-7-52q-1-10 9-10z" />
        <path d="M80 160h40l8 34H72z" />
        {[ARM, mirror(ARM), LEG, mirror(LEG)].map((p, i) => <polyline key={i} points={line(p)} />)}
      </g>
      {names.map((name, i) => {
        const p = PLACES[i], v = t[i];
        const heat = v == null ? 0 : Math.round(Math.min(1, Math.max(0, (v - 45) / 25)) * 100);
        return p && (
          <circle key={name} cx={p[0]} cy={p[1]} r={i === shown ? 8 : 6.5} className={i === shown ? "chosen" : undefined}
            style={{ fill: `color-mix(in oklab, var(--hot) ${heat}%, var(--cool))` }} onClick={() => choose(i)} />
        );
      })}
    </svg>
  );
}

/** The live robot: takes the pose of the real one, warm joints turn yellow to red. */
function Twin({ get, names, dark }: { get: Get; names: string[]; dark: boolean }) {
  const box = useRef<HTMLDivElement>(null), view = useRef<View | null>(null), order = useRef(names);
  const [state, setState] = useState<"loading" | "ready" | "failed">("loading");
  const [limits, setLimits] = useState<Map<string, { range: number[]; torque: number }>>();
  const [chosen, choose] = useState<number | null>(null);
  const [hover, setHover] = useState<Hover>(null);
  order.current = names;
  // Without data the card is empty; the drawing starts with the first pose.
  const joints = get("joints"), any = joints !== null;
  useEffect(() => {
    if (!any) return;
    let gone = false;
    setState("loading");
    void (async () => {
      try {
        const m = await import("./robot3d");
        if (gone || !box.current) return;
        const v = await m.show(box.current, (joint) => { const i = order.current.indexOf(joint); if (i >= 0) choose(i); }, setHover);
        if (gone) { v.dispose(); return; }
        view.current = v; setLimits(m.LIMITS); setState("ready");
      } catch { if (!gone) setState("failed"); }
    })();
    return () => { gone = true; view.current?.dispose(); view.current = null; };
  }, [any]);
  const motors = get("motors"), imu = get("imu"), health = get("health");
  // Old temperatures must not colour the robot, and an old tilt makes the whole pose old.
  const t = motors?.fresh ? motors.data.temperature_c : [];
  const pose = joints?.fresh && imu && !imu.fresh ? imu : joints;
  let hot = -1;
  t.forEach((v, i) => { if (v != null && (hot < 0 || v > (t[hot] ?? -Infinity))) hot = i; });
  const i = chosen ?? hot, name = names[i];
  useEffect(() => {
    const known = (a: (number | null)[] | undefined) => new Map(names.flatMap((n, k) => (a?.[k] == null ? [] : [[n, a[k]] as const])));
    view.current?.update({
      angle: known(joints?.data.q), temperature: known(motors?.fresh ? motors.data.temperature_c : undefined), roll: imu?.data.rpy[0] ?? 0, pitch: imu?.data.rpy[1] ?? 0,
      chosen: name ?? null, dark,
    });
  });
  const q = joints?.data.q[i], dq = joints?.data.dq[i], tau = joints?.data.tau[i], limit = name ? limits?.get(name) : undefined;
  const level = health?.fresh ? health.data.alerts.find((a) => a.id === `motor_hot/${name}`)?.level : undefined;
  const [low, high] = limit?.range ?? [];
  return (
    <Card title="Live robot" live={pose} size="s7" aside={state === "ready" && <button className="theme" onClick={() => view.current?.front()}>Reset view</button>}>
      <div className="twin">
        <div className="scene" ref={box}>
          {state === "loading" && <p className="muted">Loading the robot…</p>}
          {state === "failed" && <Drawing names={names} t={t} shown={i} choose={choose} />}
          {hover && <span className="tip" style={{ left: hover.x, top: hover.y }}>{hover.joint.replaceAll("_", " ")} · {motors?.fresh ? num(t[names.indexOf(hover.joint)]) : "–"} °C</span>}
        </div>
        <div>
          <label className="muted">Joint<select value={chosen ?? ""} onChange={(e) => choose(e.target.value === "" ? null : +e.target.value)}>
            <option value="">Hottest</option>
            {GROUPS.map(([title, from, to]) => (
              <optgroup key={title} label={title}>{names.slice(from, to).map((n, k) => <option key={n} value={from + k}>{n.replaceAll("_", " ")}</option>)}</optgroup>
            ))}
          </select></label>
          <p className="joint">{(name ?? "–").replaceAll("_", " ")}</p>
          <p className="figure">{motors?.fresh ? num(t[i]) : "–"}<small>°C</small></p>
          {level && <p><Badge level={level} text="Too hot" /></p>}
          {name && joints && q == null ? <p className="muted">Not fitted</p> : (
            <dl>
              <dt>Angle</dt><dd>{num(q == null ? null : q * DEG, 1)}°</dd>
              {q != null && low != null && high != null && (
                <dd className="range"><i><b style={{ left: `${Math.min(100, Math.max(0, ((q - low) / (high - low)) * 100))}%` }} /></i><span>{num(low * DEG)}°</span><span>{num(high * DEG)}°</span></dd>
              )}
              <dt>Speed</dt><dd>{num(dq == null ? null : dq * DEG)} °/s</dd>
              <dt>Torque</dt><dd>{num(tau, 1)} Nm</dd>
              {limit && <><dt className="muted">Motor limit</dt><dd className="muted">{limit.torque} Nm</dd></>}
            </dl>
          )}
          {!motors?.fresh && <p><Badge level="unknown" text="Temperatures not known" /></p>}
          <div className="scale" aria-hidden><i /><span>45</span><span>70 °C</span></div>
        </div>
      </div>
      <p className="muted small"><b>Click any of the 29 balls</b> to see that joint. Where two lie together, click again. Drag to turn, Ctrl + wheel to zoom. Pose and tilt are live; the hands are only a symbol.</p>
    </Card>
  );
}

function Joints({ get, names }: { get: Get; names: string[] }) {
  const joints = get("joints"), motors = get("motors"), health = get("health");
  const hot = (name: string) => health?.fresh ? health.data.alerts.find((a) => a.id === `motor_hot/${name}`)?.level : undefined;
  const j = joints?.data;
  return (
    <Card title="Joints" live={joints} size="s12">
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
    <Card title="Camera" size="s5 cam" aside={all.length > 1 && (
      <select aria-label="Camera" value={id} onChange={(e) => { setId(e.target.value); setFailed(false); }}>
        {!all.some((c) => c.id === id) && <option value={id}>Unplugged camera</option>}
        {all.map((c) => <option key={c.id} value={c.id}>{twice(c) ? `${c.name} (${c.id})` : c.name}</option>)}
      </select>
    )}>
      <div className="stage">
        {state === "not_shared" ? <p className="muted">The owner has not shared the camera on this network.</p> : on ? (
          <>
            <img key={id} src={`/v1/camera.mjpeg?fps=5&camera=${encodeURIComponent(id)}`} alt={`Live picture: ${name}`} onError={() => { setOn(false); setFailed(true); }} />
            <button className="over" onClick={() => setOn(false)}>Stop</button>
          </>
        ) : (
          <div>
            {failed && <p role="alert"><Badge level="critical" text="No picture from this camera" /></p>}
            <p><button onClick={() => { setFailed(false); setOn(true); }}>Show camera</button></p>
          </div>
        )}
      </div>
      <p className="muted small">{on ? "Live, 5 pictures per second. If it stops moving, start it again." : "Pictures are not recorded."}</p>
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
    <Card title="Update" size="s12">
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
  if (!all || (!all.data.left && !all.data.right)) return <Card title="Hands" size="s3 hands"><p className="muted">No hand detected</p></Card>;
  return (
    <Card title="Hands" live={all} size="s3 hands">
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
    <Card title="Robot services" live={s} size="s3 services">
      <p>{count(true)} running, {count(false)} stopped{count(null) > 0 && `, ${count(null)} unknown`} <span className="muted">(our reading of the robot’s numbers)</span></p>
      <details><summary>Show all</summary>
        <ul className="plain">{[...list].sort((a, b) => b.status - a.status).map((x) => (
          <li key={x.name}><span>{x.name}</span><span className="muted">{x.running == null ? `status ${x.status}` : x.running ? "running" : "stopped"}</span></li>
        ))}</ul>
      </details>
    </Card>
  );
}

/** "g1-20261215T154218Z-…" in the viewer's own time. */
function started(name: string): string {
  const m = /(\d{4})(\d\d)(\d\d)T(\d\d)(\d\d)(\d\d)Z/.exec(name);
  if (!m) return name;
  const t = new Date(`${m[1]}-${m[2]}-${m[3]}T${m[4]}:${m[5]}:${m[6]}Z`);
  return `From ${t.toLocaleString(undefined, { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}`;
}

function Recordings({ health }: { health: Live<Data["health"]> | null }) {
  const [list, setList] = useState<Recording[]>([]);
  const [more, setMore] = useState(false);
  const r = health?.fresh ? health.data.recorder : undefined;
  useEffect(() => {
    let alive = true;
    const load = () => fetch("/v1/flight-records").then((x) => (x.ok ? x.json() : [])).then((l: Recording[]) => { if (alive) setList(l); }).catch(() => {});
    void load();
    const t = window.setInterval(load, 10_000);
    return () => { alive = false; window.clearInterval(t); };
  }, []);
  return (
    <Card title="Flight recorder" size="s6" aside={r?.recording ? <span className="rec">Recording</span> : undefined}>
      {r && !r.recording ? <p><Badge level="warning" text={`Not recording${r.note ? `: ${r.note}` : ""}`} /></p> : <p>
        Did something go wrong? All data on this page is stored the whole time, except camera pictures. Download the file of that moment and open it with <a href="https://foxglove.dev" target="_blank" rel="noreferrer">Foxglove</a>.</p>}
      {r && r.dropped > 0 && <p><Badge level="warning" text={`${r.dropped} samples lost`} /></p>}
      <ul className="plain files">{list.slice(0, more ? undefined : 6).map((x) => (
        <li key={x.name}><a href={`/v1/flight-records/${x.name}`} title={x.name} download>{started(x.name)}</a><span className="muted">{x.active ? "still recording" : `${num(x.bytes / 1e6, 1)} MB`}</span></li>
      ))}</ul>
      <p className="muted small">{list.length > 6 && <><button className="link first" onClick={() => setMore(!more)}>{more ? "Show less" : `Show all ${list.length}`}</button> · </>}{r && `${num(r.total_mb)} MB stored. `}The oldest files are deleted by themselves.</p>
    </Card>
  );
}

function Topics({ health, info }: { health: Live<Data["health"]> | null; info: Info | null }) {
  const word = { live: "live", stale: "stopped", never: "no data" };
  const list = (
      <ul className="topics">{Object.entries(health?.data.topics ?? {}).map(([name, t]) => (
        <li key={name} className={t.state}>
          <a href={`/v1/topics/${name}`} target="_blank" rel="noreferrer">{name}</a>
          <span className="muted">{t.state === "live" ? `${t.hz < 1 ? "< 1" : num(t.hz)} per second` : word[t.state]}</span>
        </li>
      ))}</ul>
  );
  return (
    <Card title="Data for your programs" live={health} size="s12" aside={<a className="muted" href="https://github.com/haseeb-engr/g1core/blob/main/docs/api.md" target="_blank" rel="noreferrer">API guide</a>}>
      {info && <Connect info={info} topics={list} />}
      <p className="muted small">On the robot, g1core uses {num(health?.data.agent.cpu_pct, 1)}% of one processor core and {num(health?.data.agent.memory_mb)} MB of memory.</p>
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
  const [dark, setDark] = useState(() => localStorage.getItem("theme") !== "light");
  useEffect(() => {
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    localStorage.setItem("theme", dark ? "dark" : "light");
  }, [dark]);
  const names = info?.joint_names ?? [];
  const health = get("health");
  const level: Level = !connected ? "critical" : !health ? "unknown" : !health.fresh ? "critical" : health.data.level;
  useEffect(() => { document.title = info ? `${info.name} – g1core` : "g1core"; }, [info]);
  if (login && !login.logged_in) return <LoginPage />;
  return (
    <>
      <header>
        <div className="brand"><b>g1core</b><h1>{info?.name ?? "Connecting…"}</h1></div>
        <div className="right">
          {info && <span className={info.source === "robot" ? "tag" : "tag strong"}>{SOURCE[info.source]}</span>}
          <span className="tag">Read only</span>
          <button className="theme" onClick={() => setDark(!dark)}>{dark ? "Light" : "Dark"}</button>
          {login?.client && <Account name={login.client.name} />}
          <Badge level={level} text={!connected ? "No connection" : !health ? "Waiting for data" : !health.fresh ? "Old data" : level === "ok" ? "All good" : level === "unknown" ? "Waiting for data" : level === "warning" ? "Warning" : "Critical"} />
        </div>
      </header>
      {!connected && info && <p className="banner" role="alert">Connection lost. The values below are old. Reconnecting…</p>}
      <main className={connected ? undefined : "offline"}>
        <Updates />
        <Alerts health={health} />
        <Tiles get={get} />
        <Twin get={get} names={names} dark={dark} />
        {info && info.camera !== "no" && <Camera state={info.camera} />}
        <Recordings health={health} />
        <Hands get={get} />
        <Services get={get} />
        <Joints get={get} names={names} />
        <Topics health={health} info={info} />
      </main>
      <footer>Not a safety device: keep the emergency stop and the remote control at hand. · Developed by <a href="https://github.com/haseeb-engr" rel="noreferrer">Muhammad Haseeb</a> (<a href="mailto:muhammad.haseeb@iosb-ina.fraunhofer.de">muhammad.haseeb@iosb-ina.fraunhofer.de</a>) · Powered by Fraunhofer IOSB-INA · Not affiliated with Unitree{info && ` · v${info.version} · ${info.id}`}</footer>
    </>
  );
}

createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
