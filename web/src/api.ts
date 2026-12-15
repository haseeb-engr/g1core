// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
// Types mirror crates/g1core/src/contract.rs. `null` means "not known".
import { useEffect, useRef, useState } from "react";

export type Level = "ok" | "unknown" | "warning" | "critical";
export interface Info {
  camera: "yes" | "no" | "not_shared"; name: string; id: string; version: string; source: "robot" | "simulation" | "replay"; joint_names: string[] }
export interface Recording { name: string; bytes: number; active: boolean }
export interface TwoMotorHand {
  grip: "open" | "closed" | "blocked" | "between" | "unknown";
  closed_pct: number | null;
  motors: { temperature_c: number }[];
}
export interface AnyHand { kind: string; source: "built_in" | "adapter"; grip: TwoMotorHand["grip"]; closed_pct: number | null; temperature_c: number | null; fault: string | null }
export interface Hand { q: number[]; temperature_c: number[]; error: [number, number] }
export interface Imu { rpy: [number, number, number]; temperature_c: number | null }
export interface Data {
  joints: { q: (number | null)[]; dq: (number | null)[]; tau: (number | null)[] };
  motors: { temperature_c: (number | null)[]; status: (number | null)[] };
  imu: Imu;
  battery: { charge_pct: number; health_pct: number; cycles: number; voltage_v: number; current_a: number; cells_v: number[]; temperature_c: number[] };
  mode: { fsm_id: number | null; fsm_name: string | null; motion_service: string | null; mode_machine: number | null; error: string | null };
  services: { services: { name: string; status: number; running: boolean | null }[] };
  hand_motors: { left: TwoMotorHand; right: TwoMotorHand };
  hands: { left: AnyHand | null; right: AnyHand | null };
  hand_left: Hand;
  hand_right: Hand;
  odom: { velocity: [number, number, number]; body_height_m: number };
  health: {
    level: Level;
    alerts: { id: string; level: Level; text: string; for_s: number }[];
    topics: Record<string, { state: "never" | "live" | "stale"; age_ms: number | null; hz: number }>;
    agent: { cpu_pct: number; memory_mb: number; clients: number };
    recorder: { recording: boolean; note: string | null; file: string | null; total_mb: number; dropped: number };
  };
}
export type TopicName = keyof Data;

/** A value together with whether it may still be presented as current. */
export interface Live<T> { data: T; ageMs: number; fresh: boolean }
export type Get = <K extends TopicName>(topic: K) => Live<Data[K]> | null;

const RATES: Record<TopicName, number> = {
  joints: 10, imu: 10, odom: 5, hand_left: 5, hand_right: 5, hand_motors: 5, hands: 5,
  motors: 1, battery: 1, mode: 2, services: 1, health: 1,
};

interface Entry { data: unknown; ageMs: number; sentMs: number }

/**
 * Finds out how long a message was on its way, so that one delayed by a bad
 * connection is not taken for new. `now_ms` is read by the server after the
 * request began, so each measurement can only overestimate the delay; the
 * largest offset is the closest.
 */
class Clock {
  private offsets: number[] = [];
  add(requestStart: number, serverMs: number) {
    this.offsets.push(requestStart - serverMs);
    if (this.offsets.length > 6) this.offsets.shift();
  }
  clear() { this.offsets = []; }
  /** Time since the server's `sentMs`; Infinity when it cannot be known. */
  since(sentMs: number): number {
    if (this.offsets.length === 0) return Infinity;
    const ms = performance.now() - sentMs - Math.max(...this.offsets);
    // From the future: the computer slept or the server restarted.
    if (ms < -250) { this.clear(); return Infinity; }
    return Math.max(0, ms);
  }
}

export interface Login { login_required: boolean; logged_in: boolean; client: { name: string; expires_s: number } | null }

/** Sends the code; the robot answers with a cookie no script can read. Returns what went wrong. */
export async function pair(code: string): Promise<string | null> {
  try {
    const r = await fetch("/v1/pair", {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ code, browser: true }),
    });
    return r.ok ? null : ((await r.json()) as { message: string }).message;
  } catch {
    return "The robot does not answer.";
  }
}

/** Connects, reconnects by itself, and never shows an old value as current. */
export function useRobot(): { connected: boolean; login: Login | null; info: Info | null; get: Get } {
  const values = useRef(new Map<string, Entry>());
  const limits = useRef(new Map<string, number>());
  const clock = useRef(new Clock());
  const [connected, setConnected] = useState(false);
  const [info, setInfo] = useState<Info | null>(null);
  const [login, setLogin] = useState<Login | null>(null);
  const [, redraw] = useState(0);

  useEffect(() => {
    let ws: WebSocket | null = null;
    let retry: number | undefined;
    let closed = false;
    const open = async () => {
      try {
        const s = await fetch("/v1/session");
        if (!s.ok) throw new Error("not ready");
        const state = (await s.json()) as Login;
        if (closed) return;
        setLogin(state);
        if (!state.logged_in) {
          // Access was withdrawn or has run out: keep nothing on the screen.
          values.current.clear();
          setInfo(null);
          return;
        }
        const began = performance.now();
        const [i, t] = await Promise.all([fetch("/v1/info"), fetch("/v1/topics")]);
        if (!i.ok || !t.ok) throw new Error("not ready");
        const next = (await i.json()) as Info & { now_ms: number };
        const topics = (await t.json()) as { name: string; stale_after_ms: number }[];
        if (closed) return;
        clock.current.clear();
        clock.current.add(began, next.now_ms);
        // Old values keep their place but count as old from here on.
        for (const v of values.current.values()) v.ageMs = Infinity;
        setInfo((old) => {
          // Never mix values of two robots.
          if (old && old.id !== next.id) values.current.clear();
          return next;
        });
        for (const x of topics) limits.current.set(x.name, x.stale_after_ms);
      } catch {
        if (!closed) retry = window.setTimeout(open, 1500);
        return;
      }
      ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/v1/ws`);
      ws.onopen = () => { setConnected(true); ws?.send(JSON.stringify({ subscribe: RATES })); };
      ws.onmessage = (e: MessageEvent<string>) => {
        const m = JSON.parse(e.data) as { topic?: string; age_ms: number; sent_ms: number; data: unknown };
        if (m.topic) values.current.set(m.topic, { data: m.data, ageMs: m.age_ms, sentMs: m.sent_ms });
      };
      ws.onclose = () => { setConnected(false); if (!closed) retry = window.setTimeout(open, 1500); };
    };
    void open();
    const timer = window.setInterval(() => redraw((n) => n + 1), 100);
    const sync = window.setInterval(async () => {
      try {
        const began = performance.now();
        const r = await fetch("/v1/info");
        if (r.ok) clock.current.add(began, ((await r.json()) as { now_ms: number }).now_ms);
      } catch { /* the stream reports lost connections */ }
    }, 5000);
    return () => { closed = true; window.clearTimeout(retry); window.clearInterval(timer); window.clearInterval(sync); ws?.close(); };
  }, []);

  const get: Get = (topic) => {
    const v = values.current.get(topic);
    if (!v) return null;
    const ageMs = v.ageMs + clock.current.since(v.sentMs);
    return { data: v.data as never, ageMs, fresh: ageMs <= (limits.current.get(topic) ?? 1000) };
  };
  return { connected, login, info, get };
}
