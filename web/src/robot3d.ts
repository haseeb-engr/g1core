// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! The robot in 3D. Loaded only when the page shows it; draws only when something changes.
import {
  BufferAttribute, BufferGeometry, CircleGeometry, Color, DirectionalLight, DoubleSide, GridHelper, Group, HemisphereLight, type LineBasicMaterial, Mesh, MeshBasicMaterial,
  MeshStandardMaterial, PerspectiveCamera, Quaternion, Raycaster, Scene, SphereGeometry, Vector2, Vector3, WebGLRenderer,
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
export interface View { update: (s: State) => void; front: () => void; dispose: () => void }

/** Grey up to WARM, then yellow, orange, and fully red at HOT, where g1core also warns. */
export const WARM = 45, HOT = 70;
/** How far from a joint its heat is drawn, in metres. */
const NEAR = 0.05, FAR = 0.12;
const RAMP = ["#f2c14b", "#f07f2e", "#e5252a"].map((c) => new Color(c));

const all = parts as Part[];
export const LIMITS = new Map(all.flatMap((p) => (p.joint ? [[p.joint, { range: p.range!, torque: p.torque! }] as const] : [])));

function paint(out: Color, base: Color, t: number | undefined, near: number) {
  out.copy(base);
  if (t == null || t <= WARM) return;
  const x = Math.min(1, (t - WARM) / (HOT - WARM)), k = x * 2, i = Math.min(1, Math.floor(k));
  const heat = RAMP[i]!.clone().lerp(RAMP[i + 1]!, k - i);
  out.lerp(heat, near * Math.min(1, x * 5));
}

export async function show(box: HTMLElement, pick: (joint: string) => void): Promise<View> {
  const r = await fetch(file);
  if (!r.ok) throw new Error("The model could not be loaded");
  const data = await r.arrayBuffer();
  const renderer = new WebGLRenderer({ antialias: true, alpha: true, powerPreference: "low-power" });
  renderer.setPixelRatio(Math.min(2, devicePixelRatio));
  const canvas = renderer.domElement;
  box.append(canvas);

  const scene = new Scene(), camera = new PerspectiveCamera(30, 1, 0.1, 30);
  camera.up.set(0, 0, 1);
  scene.add(new HemisphereLight("#ffffff", "#5a6675", 1.9));
  for (const [x, y, z, power] of [[3, 2, 4, 2.2], [-3, -2, 2, 1]] as const) {
    const l = new DirectionalLight("#ffffff", power); l.position.set(x, y, z); scene.add(l);
  }
  const floor = new Group(), robot = new Group();
  const disc = new Mesh(new CircleGeometry(0.75, 64), new MeshBasicMaterial({ transparent: true, opacity: 0.5 }));
  const grid = new GridHelper(1, 5); grid.rotation.x = Math.PI / 2; grid.position.z = 0.002;
  floor.add(disc, grid); scene.add(floor, robot);

  const material = new MeshStandardMaterial({ vertexColors: true, flatShading: true, side: DoubleSide, roughness: 0.6, metalness: 0.15 });
  const bodies = all.map((p) => {
    const g = new BufferGeometry(), ints = new Int16Array(data, p.vertices, p.count * 3);
    g.setAttribute("position", new BufferAttribute(Float32Array.from(ints, (v) => v * 1e-4), 3));
    g.setAttribute("color", new BufferAttribute(new Float32Array(p.count * 3), 3));
    g.setIndex(new BufferAttribute(new Uint16Array(data, p.triangles, p.corners), 1));
    const mesh = new Mesh(g, material), still = new Quaternion(...((p.q ?? [0, 0, 0, 1]) as [number, number, number, number]));
    mesh.position.set(...((p.xyz ?? [0, 0, 0]) as [number, number, number]));
    mesh.quaternion.copy(still);
    return { part: p, mesh, still, axis: new Vector3(...((p.axis ?? [0, 0, 1]) as [number, number, number])), now: 0, want: 0 };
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
  const marker = new Mesh(new SphereGeometry(0.013, 20, 14), new MeshBasicMaterial({ color: "#3b9bf5", depthTest: false, transparent: true }));
  marker.renderOrder = 2; marker.visible = false;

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
    renderer.render(scene, camera);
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

  // A click, not the end of turning the view, chooses the joint nearest to the touched spot.
  let down: [number, number] = [0, 0];
  canvas.addEventListener("pointerdown", (e) => { down = [e.clientX, e.clientY]; });
  canvas.addEventListener("pointerup", (e) => {
    if (Math.hypot(e.clientX - down[0], e.clientY - down[1]) > 5) return;
    const b = canvas.getBoundingClientRect(), ray = new Raycaster();
    ray.setFromCamera(new Vector2(((e.clientX - b.left) / b.width) * 2 - 1, 1 - ((e.clientY - b.top) / b.height) * 2), camera);
    const hit = ray.intersectObject(robot)[0];
    if (!hit) return;
    let best: string | undefined, d = Infinity;
    for (const x of bodies) {
      const q = x.mesh.getWorldPosition(v).distanceTo(hit.point);
      if (x.part.joint && q < d) { d = q; best = x.part.joint; }
    }
    if (best) pick(best);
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
      const heat = `${s.dark}${[...s.temperature].join()}`;
      if (heat !== painted) {
        painted = heat; moved = true;
        const base = new Color(s.dark ? "#8e9bab" : "#aab4bf"), c = new Color(), best = new Color();
        bodies.forEach((b, i) => {
          const color = b.mesh.geometry.getAttribute("color") as BufferAttribute;
          for (let k = 0; k < color.count; k++) {
            let top = 0; best.copy(base);
            for (const h of heaters[i]!) {
              const t = s.temperature.get(h.joint), strength = t == null ? 0 : h.near[k]! * Math.max(0, t - WARM);
              if (strength > top) { top = strength; paint(c, base, t, h.near[k]!); best.copy(c); }
            }
            color.setXYZ(k, best.r, best.g, best.b);
          }
          color.needsUpdate = true;
        });
      }
      const l = `${s.dark}${s.chosen}`;
      if (l !== look) {
        look = l; moved = true;
        disc.material.color.set(s.dark ? "#2c3a4a" : "#d3dce4");
        (grid.material as LineBasicMaterial).color.set(s.dark ? "#5a6f86" : "#b4c0cb");
        const b = bodies.find((x) => x.part.joint === s.chosen);
        marker.visible = !!b; b?.mesh.add(marker);
      }
      if (moved) draw();
    },
    front,
    dispose() {
      cancelAnimationFrame(frame); frame = 1; size.disconnect(); controls.dispose();
      for (const b of bodies) b.mesh.geometry.dispose();
      material.dispose(); renderer.dispose(); canvas.remove();
    },
  };
}
