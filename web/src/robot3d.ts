// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! The robot in 3D. Loaded only when the page shows it; draws only when something changes.
import {
  BufferAttribute, BufferGeometry, CircleGeometry, Color, CylinderGeometry, DirectionalLight, EdgesGeometry, GridHelper, Group, HemisphereLight,
  LineBasicMaterial, LineSegments, Mesh, MeshBasicMaterial, MeshStandardMaterial, type Object3D, PerspectiveCamera,
  Quaternion, Scene, SphereGeometry, Vector3, WebGLRenderer,
} from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import parts from "../model/g1.json";
import file from "../model/g1.bin?url";

interface Part {
  vertices: number; count: number; triangles: number; corners: number;
  joint?: string; parent?: number; xyz?: number[]; q?: number[]; axis?: number[]; range?: number[]; torque?: number;
}
export interface State {
  /** By joint name; a joint that is missing stays straight. */
  angle: Map<string, number>; temperature: Map<string, number>;
  roll: number; pitch: number; chosen: string | null; dark: boolean;
}
/** Joint under the pointer, and where that is in the box. */
export type Hover = { joint: string; x: number; y: number } | null;
export interface View { update: (s: State) => void; front: () => void; dispose: () => void }

/** The skeleton is drawn over the see-through body. */
const SKELETON = 1;
const UP = new Vector3(0, 1, 0);

/** Grey up to WARM, then yellow, orange, and fully red at HOT, where g1core also warns. */
export const WARM = 45, HOT = 70;
/** How far from a joint its heat is drawn, in metres. */
const NEAR = 0.05, FAR = 0.12;
const RAMP = ["#f2c14b", "#f07f2e", "#e5252a"].map((c) => new Color(c));

const all = parts as Part[];
export const LIMITS = new Map(all.flatMap((p) => (p.joint ? [[p.joint, { range: p.range!, torque: p.torque! }] as const] : [])));

/** 0 for a cool joint, 1 for one that is too hot. */
const heat = (t: number | undefined) => (t == null ? 0 : Math.min(1, Math.max(0, (t - WARM) / (HOT - WARM))));
function paint(out: Color, cool: Color, x: number) {
  if (x <= 0) return out.copy(cool);
  const k = x * 2, i = Math.min(1, Math.floor(k));
  return out.copy(RAMP[i]!).lerp(RAMP[i + 1]!, k - i);
}

export async function show(box: HTMLElement, pick: (joint: string) => void, hover: (h: Hover) => void): Promise<View> {
  const r = await fetch(file);
  if (!r.ok) throw new Error("The model could not be loaded");
  const data = await r.arrayBuffer();
  const renderer = new WebGLRenderer({ antialias: true, alpha: true, powerPreference: "low-power" });
  renderer.setPixelRatio(Math.min(2, devicePixelRatio));
  renderer.autoClear = false;
  const canvas = renderer.domElement;
  box.append(canvas);

  const scene = new Scene(), camera = new PerspectiveCamera(30, 1, 0.1, 30);
  camera.up.set(0, 0, 1);
  scene.add(new HemisphereLight("#ffffff", "#5a6675", 1.9));
  for (const [x, y, z, power] of [[3, 2, 4, 2.2], [-3, -2, 2, 1]] as const) {
    const l = new DirectionalLight("#ffffff", power); l.position.set(x, y, z); scene.add(l);
  }
  for (const l of scene.children) l.layers.enable(SKELETON);
  const over = <T extends Object3D>(o: T) => { o.layers.set(SKELETON); return o; };
  const floor = new Group(), robot = new Group();
  const disc = new Mesh(new CircleGeometry(0.75, 64), new MeshBasicMaterial({ transparent: true, opacity: 0.5 }));
  const grid = new GridHelper(1, 5); grid.rotation.x = Math.PI / 2; grid.position.z = 0.002;
  floor.add(disc, grid); scene.add(floor, robot);

  const material = new MeshBasicMaterial({ vertexColors: true, transparent: true, depthWrite: false });
  const outline = new LineBasicMaterial({ transparent: true, depthWrite: false });
  const bone = new MeshStandardMaterial({ roughness: 0.45, metalness: 0.3 });
  const ball = new SphereGeometry(1, 24, 16), rod = new CylinderGeometry(1, 1, 1, 12);
  const bodies = all.map((p) => {
    const g = new BufferGeometry(), ints = new Int16Array(data, p.vertices, p.count * 3);
    g.setAttribute("position", new BufferAttribute(Float32Array.from(ints, (v) => v * 1e-4), 3));
    g.setAttribute("color", new BufferAttribute(new Float32Array(p.count * 4), 4));
    g.setIndex(new BufferAttribute(new Uint16Array(data, p.triangles, p.corners), 1));
    const mesh = new Mesh(g, material), still = new Quaternion(...((p.q ?? [0, 0, 0, 1]) as [number, number, number, number]));
    mesh.position.set(...((p.xyz ?? [0, 0, 0]) as [number, number, number]));
    mesh.quaternion.copy(still);
    mesh.add(new LineSegments(new EdgesGeometry(g, 38), outline));
    return { part: p, mesh, still, axis: new Vector3(...((p.axis ?? [0, 0, 1]) as [number, number, number])), now: 0, want: 0, hot: 0, dot: null as Mesh<SphereGeometry, MeshStandardMaterial> | null, size: p.joint?.includes("wrist") ? 0.013 : 0.018 };
  });
  // Children hang on their parents, so turning one joint moves everything behind it.
  for (const b of bodies) (b.part.parent == null ? robot : bodies[b.part.parent]!.mesh).add(b.mesh);
  // Which joints warm a body: its own one at the origin, and those that begin on it.
  const heaters = bodies.map((b, i) => {
    const at = all.flatMap((p) => (p.joint && p.parent === i ? [{ joint: p.joint, at: new Vector3(...(p.xyz as [number, number, number])) }] : []));
    if (b.part.joint) at.push({ joint: b.part.joint, at: new Vector3() });
    const pos = b.mesh.geometry.getAttribute("position"), v = new Vector3();
    return at.map(({ joint, at }) => ({ joint, near: Float32Array.from({ length: pos.count }, (_, k) => {
      const x = Math.min(1, Math.max(0, (FAR - v.fromBufferAttribute(pos, k).distanceTo(at)) / (FAR - NEAR)));
      return x * x * (3 - 2 * x);
    }) }));
  });
  // The skeleton: a ball on every joint, a pin along the axis it turns about, and a bone to the next joint.
  const join = (parent: Object3D, a: Vector3, b: Vector3, width: number) => {
    const m = over(new Mesh(rod, bone)), d = b.clone().sub(a), length = d.length();
    if (length < 1e-3) return;
    m.scale.set(width, length, width); m.position.copy(a).addScaledVector(d, 0.5);
    m.quaternion.setFromUnitVectors(UP, d.normalize()); parent.add(m);
  };
  for (const b of bodies) {
    if (b.part.parent != null) join(bodies[b.part.parent]!.mesh, new Vector3(), b.mesh.position, 0.0048);
    if (!b.part.joint) continue;
    join(b.mesh, b.axis.clone().multiplyScalar(-2.3 * b.size), b.axis.clone().multiplyScalar(2.3 * b.size), 0.003);
    b.dot = over(new Mesh(ball, new MeshStandardMaterial({ roughness: 0.35, metalness: 0.1 }))); b.dot.scale.setScalar(b.size); b.mesh.add(b.dot);
    if (b.part.joint === "waist_pitch") join(b.mesh, new Vector3(), new Vector3(0, 0, 0.43), 0.0048);
  }
  // A ring of light around the chosen joint: a larger ball behind it.
  const halo = over(new Mesh(ball, new MeshBasicMaterial({ transparent: true, opacity: 0.35, depthWrite: false })));
  halo.visible = false;

  const controls = new OrbitControls(camera, canvas);
  controls.enablePan = false; controls.minDistance = 0.8; controls.maxDistance = 5;
  // The wheel scrolls the page; zooming needs Ctrl, as on maps.
  controls.enableZoom = false;
  const wheel = (e: WheelEvent) => { controls.enableZoom = e.ctrlKey || e.metaKey; };
  canvas.addEventListener("wheel", wheel, { capture: true, passive: true });
  canvas.style.touchAction = "pan-y";
  const front = () => { camera.position.set(2.9, 1.15, 1.1); controls.target.set(0, 0, 0.64); controls.update(); draw(); };

  let frame = 0, last = 0, roll = 0, pitch = 0, wantRoll = 0, wantPitch = 0, painted = "", look = "";
  const turn = new Quaternion(), v = new Vector3();
  const feet = bodies.filter((b) => b.part.joint?.endsWith("ankle_roll"));
  const step = (time: number) => {
    frame = 0;
    const k = 1 - Math.exp(-Math.min(100, time - last || 16) / 60);
    last = time;
    let moving = false;
    const near = (now: number, want: number) => { if (Math.abs(want - now) < 5e-4) return want; moving = true; return now + (want - now) * k; };
    for (const b of bodies) {
      if (!b.part.joint) continue;
      b.now = near(b.now, b.want);
      b.mesh.quaternion.copy(b.still).multiply(turn.setFromAxisAngle(b.axis, b.now));
    }
    roll = near(roll, wantRoll); pitch = near(pitch, wantPitch);
    robot.rotation.set(roll, pitch, 0, "ZYX");
    // Nobody measures the height above the floor: the lower foot is put on it.
    robot.position.z = 0; robot.updateMatrixWorld(true);
    let low = Infinity;
    for (const f of feet) {
      const pos = f.mesh.geometry.getAttribute("position");
      for (let i = 0; i < pos.count; i += 3) low = Math.min(low, v.fromBufferAttribute(pos, i).applyMatrix4(f.mesh.matrixWorld).z);
    }
    robot.position.z = -low;
    renderer.clear(); camera.layers.set(0); renderer.render(scene, camera);
    renderer.clearDepth(); camera.layers.set(SKELETON); renderer.render(scene, camera);
    if (moving) draw(); else last = 0;
  };
  const draw = () => { if (!frame) frame = requestAnimationFrame(step); };
  controls.addEventListener("change", draw);
  const size = new ResizeObserver(() => {
    const w = box.clientWidth, h = box.clientHeight;
    if (!w || !h) return;
    renderer.setSize(w, h); camera.aspect = w / h;
    camera.fov = w / h < 0.62 ? 46 : 30; camera.updateProjectionMatrix(); draw();
  });
  size.observe(box);

  // The joint nearest to the pointer on the screen. Some lie on top of each other: clicking again takes the next.
  let chosen: string | null = null, over_: string | null = null, down: [number, number] = [0, 0];
  const around = (e: PointerEvent) => {
    const b = canvas.getBoundingClientRect(), px = e.clientX - b.left, py = e.clientY - b.top, reach = e.pointerType === "mouse" ? 16 : 28;
    return bodies.flatMap((x) => {
      if (!x.part.joint) return [];
      x.mesh.getWorldPosition(v).project(camera);
      const at = { joint: x.part.joint, x: ((v.x + 1) / 2) * b.width, y: ((1 - v.y) / 2) * b.height };
      const d = Math.hypot(at.x - px, at.y - py);
      return d < reach ? [{ ...at, d }] : [];
    }).sort((a, b) => a.d - b.d);
  };
  const point = (h: Hover) => {
    if ((h?.joint ?? null) === over_) return;
    over_ = h?.joint ?? null; canvas.style.cursor = h ? "pointer" : ""; hover(h); sizes(); draw();
  };
  const sizes = () => { for (const b of bodies) b.dot?.scale.setScalar(b.size * (b.part.joint === over_ ? 1.5 : 1 + 0.35 * b.hot)); };
  canvas.addEventListener("pointermove", (e) => { if (e.pointerType === "mouse") point(e.buttons ? null : around(e)[0] ?? null); });
  canvas.addEventListener("pointerleave", () => point(null));
  canvas.addEventListener("pointerdown", (e) => { down = [e.clientX, e.clientY]; });
  canvas.addEventListener("pointerup", (e) => {
    // Not at the end of turning the view.
    if (Math.hypot(e.clientX - down[0], e.clientY - down[1]) > 5) return;
    const near = around(e), same = near.filter((x) => x.d < near[0]!.d + 5);
    const next = same[(same.findIndex((x) => x.joint === chosen) + 1) % same.length];
    if (next) pick(next.joint);
  });
  front();

  return {
    update(s) {
      let moved = false;
      for (const b of bodies) {
        const want = (b.part.joint && s.angle.get(b.part.joint)) || 0;
        if (Math.abs(want - b.want) > 1e-3) { b.want = want; moved = true; }
      }
      if (Math.abs(s.roll - wantRoll) > 1e-3 || Math.abs(s.pitch - wantPitch) > 1e-3) { wantRoll = s.roll; wantPitch = s.pitch; moved = true; }
      const temperatures = `${s.dark}${[...s.temperature].join()}`;
      if (temperatures !== painted) {
        painted = temperatures; moved = true;
        const shell = new Color(s.dark ? "#9cc0e4" : "#5f7f9f"), cool = new Color(s.dark ? "#4da3f7" : "#2477d4"), c = new Color();
        const faint = s.dark ? 0.07 : 0.1;
        bodies.forEach((b, i) => {
          const color = b.mesh.geometry.getAttribute("color") as BufferAttribute;
          for (let k = 0; k < color.count; k++) {
            let top = 0, x = 0;
            for (const h of heaters[i]!) { const t = heat(s.temperature.get(h.joint)), glow = h.near[k]! * t; if (glow > top) { top = glow; x = t; } }
            paint(c, shell, x);
            color.setXYZW(k, c.r, c.g, c.b, faint + 0.38 * top);
          }
          color.needsUpdate = true;
          if (!b.dot || !b.part.joint) return;
          b.hot = heat(s.temperature.get(b.part.joint));
          paint(b.dot.material.color, cool, b.hot);
          b.dot.material.emissive.copy(b.dot.material.color); b.dot.material.emissiveIntensity = 0.3 + 0.4 * b.hot;
        });
        sizes();
      }
      const l = `${s.dark}${s.chosen}`;
      if (l !== look) {
        look = l; moved = true;
        disc.material.color.set(s.dark ? "#2c3a4a" : "#d3dce4");
        (grid.material as LineBasicMaterial).color.set(s.dark ? "#5a6f86" : "#b4c0cb");
        outline.color.set(s.dark ? "#9cc0e4" : "#4f6a85"); outline.opacity = s.dark ? 0.16 : 0.22;
        bone.color.set(s.dark ? "#d5dde6" : "#6d7a88");
        (halo.material as MeshBasicMaterial).color.set(s.dark ? "#ffffff" : "#16202b");
        chosen = s.chosen;
        const b = bodies.find((x) => x.part.joint === s.chosen);
        halo.visible = !!b;
        if (b) { b.mesh.add(halo); halo.scale.setScalar(b.size * 2.1); }
      }
      if (moved) draw();
    },
    front,
    dispose() {
      cancelAnimationFrame(frame); frame = 1; size.disconnect(); controls.dispose();
      scene.traverse((o) => { if (o instanceof Mesh || o instanceof LineSegments) { o.geometry.dispose(); (o.material as MeshBasicMaterial).dispose(); } });
      renderer.dispose(); canvas.remove();
    },
  };
}
