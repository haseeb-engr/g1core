// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! How to get the data into one's own program: ready commands for the robot on this page.
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { Info } from "./api";

const REPO = "https://github.com/haseeb-engr/g1core";
const INSTALL = `pip install "git+${REPO}#subdirectory=clients/python"`;
const TABS = ["Python", "ROS 2", "HTTP"] as const;

/** The same as `ros_name` in clients/ros2/g1core_ros2/g1core_ros2/bridge.py. */
export function rosName(name: string): string {
  const n = name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "");
  return !n ? "robot" : /^[a-z]/.test(n) ? n : `robot_${n}`;
}

async function copy(text: string): Promise<boolean> {
  try { await navigator.clipboard.writeText(text); return true; } catch { /* only on encrypted pages */ }
  const t = document.createElement("textarea");
  t.value = text; t.style.position = "fixed"; t.style.opacity = "0";
  document.body.append(t); t.select();
  try { return document.execCommand("copy"); } catch { return false; } finally { t.remove(); }
}

function Code({ title, text }: { title: string; text: string }) {
  const [said, say] = useState("Copy");
  const press = async () => { say((await copy(text)) ? "Copied" : "Select and copy by hand"); window.setTimeout(() => say("Copy"), 2000); };
  return (
    <div className="code">
      <p><b>{title}</b><button className="theme" aria-label={`Copy: ${title}`} onClick={() => void press()}><span aria-live="polite">{said}</span></button></p>
      <pre tabIndex={0}>{text}</pre>
    </div>
  );
}

function Ros({ info, address }: { info: Info; address: string }) {
  const [cameras, setCameras] = useState<{ id: string; name: string }[]>([]);
  useEffect(() => {
    if (info.camera !== "yes") return;
    let gone = false;
    fetch("/v1/cameras").then((r) => (r.ok ? r.json() : [])).then((c) => { if (!gone) setCameras(c); }).catch(() => {});
    return () => { gone = true; };
  }, [info.camera]);
  const ns = rosName(info.name);
  const topics: [string, string, string][] = [
    [`/${ns}/joint_states`, "sensor_msgs/JointState", "20 per second"],
    [`/${ns}/imu`, "sensor_msgs/Imu", "20 per second, pelvis"],
    [`/${ns}/imu_torso`, "sensor_msgs/Imu", "20 per second, torso"],
    [`/${ns}/battery`, "sensor_msgs/BatteryState", "1 per second"],
    ...cameras.map((c): [string, string, string] => [
      `/${ns}/${c.id === "head" ? "camera" : `camera_${rosName(c.id)}`}/image_raw/compressed`, "sensor_msgs/CompressedImage", `${c.name}, 10 per second while somebody subscribes`]),
    ["/diagnostics", "diagnostic_msgs/DiagnosticArray", "alerts, mode, motor temperatures"],
  ];
  return (
    <>
      <p>A small bridge on <b>your computer</b> turns the data into normal ROS 2 topics. The robot needs no ROS. The bridge only reads, it cannot move the robot.</p>
      <div className="codes">
        <Code title="1. Install once (with ROS 2 sourced)" text={`git clone ${REPO}\npython3 -m pip install ./g1core/clients/python\nmkdir -p ~/ros_ws/src\ncp -r g1core/clients/ros2/g1core_ros2 ~/ros_ws/src/\ncd ~/ros_ws && colcon build`} />
        <div>
          <Code title="2. Start the bridge" text={`. ~/ros_ws/install/setup.bash\nros2 run g1core_ros2 bridge ${address}`} />
          <Code title="3. Use it, in another terminal" text={`ros2 topic echo /${ns}/joint_states`} />
        </div>
      </div>
      <table className="ros"><thead><tr><th>Topic of this robot</th><th>Message</th><th>What</th></tr></thead>
        <tbody>{topics.map(([t, m, w]) => <tr key={t}><th scope="row"><code>{t}</code></th><td><code>{m}</code></td><td>{w}</td></tr>)}</tbody>
      </table>
      <p className="muted small">Tested with Humble; on Foxy the cameras are not tested. Hands and odometry are not in ROS 2 yet. <a href={`${REPO}/blob/main/clients/ros2/README.md`} target="_blank" rel="noreferrer">More about the bridge</a></p>
    </>
  );
}

export function Connect({ info, topics }: { info: Info; topics: ReactNode }) {
  const [tab, setTab] = useState(0);
  const bar = useRef<HTMLDivElement>(null);
  // On the encrypted page programs need a key; they then use the robot's name in place of the address.
  const locked = location.protocol === "https:";
  const python = JSON.stringify(locked ? info.name : location.origin);
  const address = locked ? `'${info.name.replaceAll("'", `'\\''`)}'` : location.origin;
  const keys = (e: KeyboardEvent) => {
    const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    const next = (tab + step + TABS.length) % TABS.length;
    setTab(next); (bar.current?.children[next] as HTMLElement).focus();
  };
  return (
    <>
      <div className="tabs" role="tablist" aria-label="Way to get the data" ref={bar} onKeyDown={keys}>
        {TABS.map((t, i) => <button key={t} role="tab" id={`tab${i}`} aria-controls="way" aria-selected={i === tab} tabIndex={i === tab ? 0 : -1} onClick={() => setTab(i)}>{t}</button>)}
      </div>
      <div role="tabpanel" id="way" aria-labelledby={`tab${tab}`}>
        {locked && <p>This robot's encrypted door needs a key on your computer first: <a href={`${REPO}/blob/main/docs/api.md`} target="_blank" rel="noreferrer">how to pair it</a>. If pairing printed another name than “{info.name}”, use that one in the commands.</p>}
        {tab === 0 && (
          <div className="codes">
            <Code title="1. Install once, on your computer" text={INSTALL} />
            <Code title="2. Print the left knee and the battery, live" text={`from g1core import Robot\n\nrobot = Robot(${python})\nfor msg in robot.subscribe(joints=5, battery=1):\n    if not msg.fresh:\n        print(msg.topic, "is old")\n    elif msg.topic == "joints":\n        print("left knee", msg.data["q"][3], "rad")\n    else:\n        print("battery", msg.data["charge_pct"], "%")`} />
            {info.camera === "yes" && <Code title="One camera picture" text={`from g1core import Robot\n\nrobot = Robot(${python})\nopen("now.jpg", "wb").write(robot.picture().jpeg)`} />}
          </div>
        )}
        {tab === 1 && <Ros info={info} address={address} />}
        {tab === 2 && (
          <>
            <p>Plain JSON, for any language. Click a topic to see its latest value.</p>
            {!locked && (
              <div className="codes">
                <Code title="Latest value" text={`curl "${address}/v1/topics/battery"`} />
                <Code title="All topics with their format" text={`curl "${address}/v1/topics"`} />
              </div>
            )}
            {topics}
          </>
        )}
      </div>
    </>
  );
}
