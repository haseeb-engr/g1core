// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
// Makes the small robot model of the page from Unitree's description (BSD-3-Clause, see LICENSE-unitree.txt):
//   git clone https://github.com/unitreerobotics/unitree_ros
//   node model/build.mjs unitree_ros/robots/g1_description/g1_29dof_rev_1_0.urdf
// Everything rigidly connected becomes one body, so there are 30: the pelvis and one behind each joint.
import fs from "node:fs";
import path from "node:path";
import { Matrix4, Euler, Quaternion, Vector3 } from "three";
import { MeshoptSimplifier } from "meshoptimizer";

const TRIANGLES = 30_000;
const file = process.argv[2], text = fs.readFileSync(file, "utf8").replace(/<!--[\s\S]*?-->/g, "");
const attr = (s, k) => new RegExp(`\\b${k}="([^"]*)"`).exec(s ?? "")?.[1];
const nums = (s, k, otherwise) => (attr(s, k) ?? otherwise).trim().split(/\s+/).map(Number);
const tag = (s, t) => new RegExp(`<${t}\\b[^>]*>`).exec(s)?.[0];
const pose = (s) => {
  const o = tag(s, "origin"), [r, p, y] = nums(o, "rpy", "0 0 0");
  return { xyz: nums(o, "xyz", "0 0 0"), q: new Quaternion().setFromEuler(new Euler(r, p, y, "ZYX")) };
};
const matrix = (s) => { const p = pose(s); return new Matrix4().compose(new Vector3(...p.xyz), p.q, new Vector3(1, 1, 1)); };
const blocks = (t) => [...text.matchAll(new RegExp(`<${t} name="([^"]+)"[^>]*?(?:/>|>([\\s\\S]*?)</${t}>)`, "g"))].map((m) => [m[1], m[0]]);

const links = new Map(blocks("link")), joints = blocks("joint");
const bodies = [{ link: "pelvis" }];
for (const [name, s] of joints) if (attr(s, "type") === "revolute") bodies.push({ link: attr(tag(s, "child"), "link"), name, s });
const index = new Map(bodies.map((b, i) => [b.link, i]));
// Where each link sits: the body it belongs to and its place in it.
const place = (link) => {
  if (index.has(link)) return [index.get(link), new Matrix4()];
  const [, s] = joints.find(([, j]) => attr(tag(j, "child"), "link") === link);
  const [body, m] = place(attr(tag(s, "parent"), "link"));
  return [body, m.multiply(matrix(s))];
};

const soup = bodies.map(() => []);
let before = 0;
for (const [link, s] of links) {
  for (const v of s.match(/<visual>[\s\S]*?<\/visual>/g) ?? []) {
    const name = attr(tag(v, "mesh"), "filename");
    if (!name) continue;
    const [body, m] = place(link), b = fs.readFileSync(path.join(path.dirname(file), name)), n = b.readUInt32LE(80);
    m.multiply(matrix(v)); before += n;
    for (let t = 0; t < n; t++) for (let k = 0; k < 3; k++) {
      const at = 84 + t * 50 + 12 + k * 12;
      soup[body].push(new Vector3(b.readFloatLE(at), b.readFloatLE(at + 4), b.readFloatLE(at + 8)).applyMatrix4(m));
    }
  }
}

await MeshoptSimplifier.ready;
const chunks = [], out = [];
let offset = 0, after = 0;
const put = (a) => { const b = Buffer.from(a.buffer, a.byteOffset, a.byteLength), pad = Buffer.alloc((4 - (b.length % 4)) % 4), at = offset; chunks.push(b, pad); offset += b.length + pad.length; return at; };
for (const [i, body] of bodies.entries()) {
  const ids = new Map(), pos = [], idx = [];
  for (const p of soup[i]) {
    const k = p.toArray().map((x) => Math.round(x * 1e5)).join();
    if (!ids.has(k)) { ids.set(k, pos.length / 3); pos.push(...p.toArray()); }
    idx.push(ids.get(k));
  }
  const want = Math.max(900, Math.floor((idx.length / 3 / before) * TRIANGLES * 0.6)) * 3;
  const [small] = MeshoptSimplifier.simplify(new Uint32Array(idx), new Float32Array(pos), 3, Math.min(want, idx.length), 0.05, ["Prune"]);
  const used = new Map(), v = [], n = [];
  for (const k of small) { if (!used.has(k)) { used.set(k, used.size); v.push(pos[3 * k], pos[3 * k + 1], pos[3 * k + 2]); } n.push(used.get(k)); }
  // Tenths of a millimetre are exact enough and fit in 16 bits.
  const entry = { vertices: put(Int16Array.from(v, (x) => Math.round(x * 1e4))), count: v.length / 3, triangles: put(Uint16Array.from(n)), corners: n.length };
  after += n.length / 3;
  if (body.s) {
    const p = pose(body.s), l = tag(body.s, "limit"), round = (x) => +x.toFixed(6);
    Object.assign(entry, { joint: body.name.replace(/_joint$/, ""), parent: place(attr(tag(body.s, "parent"), "link"))[0], xyz: p.xyz, q: p.q.toArray().map(round), axis: nums(tag(body.s, "axis"), "xyz", "1 0 0"), range: [+attr(l, "lower"), +attr(l, "upper")], torque: +attr(l, "effort") });
  }
  out.push(entry);
}
const here = import.meta.dirname;
fs.writeFileSync(path.join(here, "g1.bin"), Buffer.concat(chunks));
fs.writeFileSync(path.join(here, "g1.json"), `[\n${out.map((x) => `  ${JSON.stringify(x)}`).join(",\n")}\n]\n`);
console.log(`${before} -> ${after} triangles, ${(offset / 1000).toFixed(0)} KB, ${out.length} bodies`);
