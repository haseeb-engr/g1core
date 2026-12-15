// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! The public data contract (`v1`): topic names and the type of each topic.
//!
//! Other people's programs depend on this file. Adding an optional field is
//! allowed; renaming, removing or changing the meaning of a field is not.
//! `null` always means "not known", never zero.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

pub const API_VERSION: &str = "v1";

/// Body joints in the robot's own motor order.
pub const JOINT_NAMES: [&str; 29] = [
    "left_hip_pitch",
    "left_hip_roll",
    "left_hip_yaw",
    "left_knee",
    "left_ankle_pitch",
    "left_ankle_roll",
    "right_hip_pitch",
    "right_hip_roll",
    "right_hip_yaw",
    "right_knee",
    "right_ankle_pitch",
    "right_ankle_roll",
    "waist_yaw",
    "waist_roll",
    "waist_pitch",
    "left_shoulder_pitch",
    "left_shoulder_roll",
    "left_shoulder_yaw",
    "left_elbow",
    "left_wrist_roll",
    "left_wrist_pitch",
    "left_wrist_yaw",
    "right_shoulder_pitch",
    "right_shoulder_roll",
    "right_shoulder_yaw",
    "right_elbow",
    "right_wrist_roll",
    "right_wrist_pitch",
    "right_wrist_yaw",
];

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Joints {
    /// Joint position in rad, order of `joint_names`. `null`: no motor there.
    pub q: Vec<Option<f32>>,
    /// Joint speed in rad/s.
    pub dq: Vec<Option<f32>>,
    /// Torque as estimated by the robot, in Nm.
    pub tau: Vec<Option<f32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Motors {
    /// Motor temperature in °C, order of `joint_names`. `null`: no motor there.
    pub temperature_c: Vec<Option<i16>>,
    /// Motor supply voltage in V.
    pub voltage_v: Vec<Option<f32>>,
    /// Status word reported by the motor; 0 is normal. Meaning of other values
    /// is not published by the vendor.
    pub status: Vec<Option<u32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Imu {
    /// Orientation as w, x, y, z.
    pub quat_wxyz: [f32; 4],
    /// Roll, pitch, yaw in rad.
    pub rpy: [f32; 3],
    /// Angular rate in rad/s.
    pub gyro: [f32; 3],
    /// Acceleration in m/s².
    pub accel: [f32; 3],
    pub temperature_c: Option<i16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Battery {
    /// State of charge in percent.
    pub charge_pct: u8,
    /// State of health in percent.
    pub health_pct: u8,
    pub cycles: u16,
    /// Pack voltage in V.
    pub voltage_v: f32,
    /// Current in A; negative while discharging.
    pub current_a: f32,
    /// Voltage of each cell in V.
    pub cells_v: Vec<f32>,
    /// Battery temperature sensors in °C.
    pub temperature_c: Vec<i16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Mode {
    /// Number of the robot's current control mode (FSM id).
    pub fsm_id: Option<i32>,
    /// Readable name. "Unknown mode" when the number is not in our table.
    pub fsm_name: Option<String>,
    /// Active motion service, e.g. "ai". Empty when released.
    pub motion_service: Option<String>,
    /// Body type number reported by the robot.
    pub mode_machine: Option<u8>,
    /// Why the mode could not be read, if so.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Services {
    pub services: Vec<Service>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Service {
    pub name: String,
    /// Raw number from the robot.
    pub status: i32,
    /// Our reading of `status` (0 = running, 1 = stopped), inferred from
    /// observation, not from vendor documentation.
    pub running: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Hand {
    /// Finger joint positions in rad, in the hand's own motor order.
    pub q: Vec<f32>,
    pub temperature_c: Vec<i16>,
    /// Raw pressure values per pad. `null`: no sensor at that place.
    pub pressure_raw: Vec<Vec<Option<f32>>>,
    /// Error words; 0 is normal.
    pub error: [u32; 2],
}

/// Any kind of hand or gripper, always in the same form.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Hands {
    /// `null`: no hand is known on this side.
    pub left: Option<AnyHand>,
    pub right: Option<AnyHand>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct AnyHand {
    /// "two_motor", "dex3", or the name an adapter gives, e.g. "dex1".
    pub kind: String,
    pub source: HandSource,
    pub grip: Grip,
    /// 0 is open, 100 is fully closed.
    pub closed_pct: Option<u8>,
    /// Hottest motor in °C.
    pub temperature_c: Option<i16>,
    /// What is wrong with the hand, if it says so.
    pub fault: Option<String>,
    /// Anything else this kind of hand reports; differs from kind to kind.
    pub extra: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HandSource {
    /// Read by g1core itself.
    BuiltIn,
    /// Sent by a separate program on the robot.
    Adapter,
}

/// Hands driven through the body's motor list (Dex2/5: two motors per hand,
/// one for the thumb and one for the other fingers; which is which is not known).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct HandMotors {
    pub left: TwoMotorHand,
    pub right: TwoMotorHand,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct TwoMotorHand {
    pub grip: Grip,
    /// 0 is open, 100 is where the empty hand stops. `null` while the motors are off.
    pub closed_pct: Option<u8>,
    pub motors: Vec<HandMotor>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Grip {
    Open,
    /// Fully closed. A thin object, such as paper, cannot be told apart from nothing.
    Closed,
    /// Pushes to close but has stopped before the end: probably holds something.
    Blocked,
    /// Partly closed or moving.
    Between,
    /// Not known, for example because the hand's motors are off.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct HandMotor {
    /// Angle at the motor in rad, not at the finger. `null` while the motor is off.
    pub position: Option<f32>,
    /// Speed in rad/s.
    pub speed: f32,
    /// Torque as estimated by the robot, in Nm. Positive closes.
    pub tau: f32,
    pub temperature_c: i16,
    pub voltage_v: f32,
    /// Status word reported by the motor; 0 is normal.
    pub status: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Odom {
    /// Position in m from where the robot was started. Drifts; not a map position.
    pub position: [f32; 3],
    /// Velocity in m/s.
    pub velocity: [f32; 3],
    /// Turning speed in rad/s.
    pub yaw_speed: f32,
    pub body_height_m: f32,
}

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    /// Not enough data to say.
    Unknown,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Health {
    /// Worst level of all alerts.
    pub level: Level,
    pub alerts: Vec<Alert>,
    /// Data status of every topic.
    pub topics: BTreeMap<String, Link>,
    pub agent: AgentUsage,
    pub recorder: RecorderStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Alert {
    /// Stable identifier, e.g. "battery_low" or "motor_hot/left_knee".
    pub id: String,
    pub level: Level,
    pub text: String,
    /// Seconds since this alert appeared.
    pub for_s: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LinkState {
    /// Nothing received since the agent started.
    Never,
    Live,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Link {
    pub state: LinkState,
    pub age_ms: Option<u64>,
    /// Samples published by the agent per second.
    pub hz: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct AgentUsage {
    /// Percent of one processor core.
    pub cpu_pct: f32,
    pub memory_mb: f32,
    pub clients: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct RecorderStatus {
    pub recording: bool,
    /// Reason when not recording.
    pub note: Option<String>,
    pub file: Option<String>,
    pub total_mb: f32,
    /// Samples that could not be recorded because the disk was too slow.
    pub dropped: u64,
}

macro_rules! topics {
    ($($variant:ident, $name:literal, $ty:ty, $stale:literal, $text:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Topic { $($variant),* }

        impl Topic {
            pub const ALL: &'static [Topic] = &[$(Topic::$variant),*];

            pub fn name(self) -> &'static str {
                match self { $(Topic::$variant => $name),* }
            }
            pub fn from_name(name: &str) -> Option<Topic> {
                match name { $($name => Some(Topic::$variant),)* _ => None }
            }
            pub fn description(self) -> &'static str {
                match self { $(Topic::$variant => $text),* }
            }
            /// Age after which the last value must not be presented as current.
            pub fn stale_after_ms(self) -> u64 {
                match self { $(Topic::$variant => $stale),* }
            }
            pub fn schema(self) -> serde_json::Value {
                match self { $(Topic::$variant => schemars::schema_for!($ty).to_value()),* }
            }
            /// Parses untrusted data as this topic's type and writes it again.
            pub fn validate(self, json: &[u8]) -> serde_json::Result<Box<RawValue>> {
                match self { $(Topic::$variant => {
                    let v: $ty = serde_json::from_slice(json)?;
                    serde_json::value::to_raw_value(&v)
                }),* }
            }
        }
    };
}

topics! {
    Joints, "joints", Joints, 500, "Position, speed and torque of every body joint";
    Motors, "motors", Motors, 2000, "Temperature, voltage and status of every body motor";
    Imu, "imu", Imu, 500, "Motion sensor in the pelvis";
    TorsoImu, "imu_torso", Imu, 500, "Motion sensor in the torso";
    Battery, "battery", Battery, 5000, "Charge, voltage, current and cell voltages";
    Mode, "mode", Mode, 5000, "Control mode the robot is in";
    Services, "services", Services, 15000, "Programs on the robot's internal computer";
    HandLeft, "hand_left", Hand, 1000, "Left Dex3 hand";
    HandRight, "hand_right", Hand, 1000, "Right Dex3 hand";
    HandMotors, "hand_motors", HandMotors, 1000, "Open or closed, for hands with two motors each (Dex2/5)";
    Hands, "hands", Hands, 1000, "Both hands in one form, whatever their kind: open or closed, temperature, faults";
    Odom, "odom", Odom, 1000, "Position and velocity estimated by the robot";
    Health, "health", Health, 3000, "Alerts, data status and load of this program";
}

/// Names from the vendor's SDK and from observation. Numbers not listed are unknown.
pub fn fsm_name(id: i32) -> &'static str {
    match id {
        0 => "Zero torque",
        1 => "Damping",
        2 => "Squat",
        3 => "Sit",
        4 => "Standing, locked",
        500 => "Walking",
        501 => "Walking, 3-joint waist",
        _ => "Unknown mode",
    }
}
