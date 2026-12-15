// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Lets AI assistants look at the robot (Model Context Protocol, "streamable
//! HTTP" without sessions: each request gets one JSON answer).
//!
//! READ ONLY. The same entry is offered without login on the network, so no
//! tool here may ever change or move anything.

use crate::api::{App, ShowCamera};
use crate::contract::{Battery, Hands, Health, Mode, Motors, Topic, JOINT_NAMES};
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub async fn handle(
    State(app): State<App>,
    Extension(show): Extension<ShowCamera>,
    Json(m): Json<Value>,
) -> Response {
    let eyes = show.0 && app.cameras.exist();
    let method = m.get("method").and_then(Value::as_str);
    let id = m.get("id").filter(|i| i.is_string() || i.is_number());
    let (Some(method), Some(id)) = (method, id) else {
        // Notifications and answers need no reply; anything else is malformed.
        return if m.is_object() && m.get("id").is_none() && method.is_some() {
            StatusCode::ACCEPTED.into_response()
        } else {
            let e = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "not a single JSON-RPC request"}});
            (StatusCode::BAD_REQUEST, Json(e)).into_response()
        };
    };
    let params = m.get("params").unwrap_or(&Value::Null);
    let answer = match method {
        "initialize" => Ok(initialize(&app, params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools(eyes)})),
        "tools/call" => call(&app, eyes, params).await,
        _ => Err((-32601, "unknown method")),
    };
    Json(match answer {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    })
    .into_response()
}

fn initialize(app: &App, params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = VERSIONS
        .iter()
        .find(|v| Some(**v) == asked)
        .unwrap_or(&VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "g1core", "version": app.info.version},
        "instructions": format!(
            "Live data of the Unitree G1 robot {:?} (source: {}). Read only: you cannot move the robot. \
             `null` means not known; never present it, or data with fresh=false, as the current state. \
             This is not a safety device: do not tell people that it is safe to approach the robot.",
            app.info.name, app.info.source
        ),
    })
}

fn tools(eyes: bool) -> Value {
    let names: Vec<_> = Topic::ALL.iter().map(|t| t.name()).collect();
    let topics: Vec<_> = Topic::ALL
        .iter()
        .map(|t| format!("{}: {}", t.name(), t.description()))
        .collect();
    let none = json!({"type": "object", "properties": {}, "additionalProperties": false});
    let hints = json!({"readOnlyHint": true, "openWorldHint": false});
    let mut list = json!([
        {
            "name": "get_status",
            "description": "Overview of the robot now: control mode, battery, hottest motor, hands open or closed, alerts. Start here.",
            "inputSchema": none, "annotations": hints,
        },
        {
            "name": "read_topic",
            "description": format!("Latest value of one data topic, with its age. {}. Joint values follow this order: {}.", topics.join("; "), JOINT_NAMES.join(", ")),
            "inputSchema": {
                "type": "object", "required": ["topic"], "additionalProperties": false,
                "properties": {"topic": {"type": "string", "enum": names}},
            },
            "annotations": hints,
        },
        {
            "name": "list_flight_records",
            "description": "Files with what the robot did earlier (MCAP, names contain the start time in UTC). Contents cannot be read here.",
            "inputSchema": none, "annotations": hints,
        },
    ]);
    if eyes {
        let tool = json!({
            "name": "look",
            "description": "One current picture from a camera of the robot, normally the head camera. It may show people: describe what matters for the question, and do not try to identify anybody.",
            "inputSchema": {"type": "object", "additionalProperties": false, "properties": {
                "camera": {"type": "string", "description": "Only for another camera than the head camera: its id. Every answer lists them."},
            }},
            "annotations": hints,
        });
        list.as_array_mut().expect("is a list").push(tool);
    }
    list
}

async fn call(app: &App, eyes: bool, params: &Value) -> Result<Value, (i32, &'static str)> {
    let text = match params.get("name").and_then(Value::as_str) {
        Some("get_status") => status(app).to_string(),
        Some("list_flight_records") => json!(app.recorder.list()).to_string(),
        Some("read_topic") => {
            let topic = params.pointer("/arguments/topic").and_then(Value::as_str);
            match topic.and_then(Topic::from_name) {
                Some(t) => app.store.envelope(t),
                None => return Err((-32602, "unknown topic; see the tool's schema")),
            }
        }
        Some("look") if eyes => {
            let id = params.pointer("/arguments/camera").and_then(Value::as_str);
            return Ok(look(app, id).await);
        }
        _ => return Err((-32602, "unknown tool")),
    };
    Ok(json!({"content": [{"type": "text", "text": text}], "isError": false}))
}

async fn look(app: &App, id: Option<&str>) -> Value {
    use base64::Engine;
    let all = app.cameras.list();
    let ids: Vec<_> = all
        .iter()
        .map(|c| format!("{} ({})", c.id, c.name))
        .collect();
    let ids = ids.join(", ");
    let Some(camera) = app.cameras.get(id) else {
        let text = format!("There is no such camera. Cameras: {ids}");
        return json!({"isError": true, "content": [{"type": "text", "text": text}]});
    };
    let id = id.unwrap_or(crate::cameras::HEAD);
    match camera.next(0).await {
        Ok(p) => json!({"isError": false, "content": [
            {"type": "image", "mimeType": "image/jpeg", "data": base64::engine::general_purpose::STANDARD.encode(&p.jpeg)},
            {"type": "text", "text": format!("Camera {id:?} of {:?} (source: {}), {} ms ago. Cameras: {ids}", app.info.name, app.info.source, p.at.elapsed().as_millis())},
        ]}),
        Err(e) => {
            json!({"isError": true, "content": [{"type": "text", "text": format!("No picture: {e}")}]})
        }
    }
}

/// Only current values; whatever is old or missing is `null`.
fn status(app: &App) -> Value {
    let s = &app.store;
    let hottest = s.get_live::<Motors>(Topic::Motors).and_then(|m| {
        let hot = m.temperature_c.iter().zip(JOINT_NAMES);
        hot.filter_map(|(t, n)| t.map(|t| (t, n))).max()
    });
    let battery = s.get_live::<Battery>(Topic::Battery);
    let mode = s.get_live::<Mode>(Topic::Mode);
    let hands = s
        .get_live::<Hands>(Topic::Hands)
        .filter(|h| h.left.is_some() || h.right.is_some());
    let hand =
        |h: Option<crate::contract::AnyHand>| h.map(|h| json!({"kind": h.kind, "grip": h.grip}));
    let health = s.get_live::<Health>(Topic::Health);
    json!({
        "robot": app.info.name,
        "source": app.info.source,
        "mode": mode.map(|m| json!({"number": m.fsm_id, "name": m.fsm_name, "problem": m.error})),
        "battery": battery.map(|b| json!({"charge_pct": b.charge_pct, "voltage_v": b.voltage_v, "current_a": b.current_a})),
        "hottest_body_motor": hottest.map(|(t, n)| json!({"joint": n, "temperature_c": t})),
        "hands": hands.map(|h| json!({"left": hand(h.left), "right": hand(h.right)})),
        "health": health.map(|h| json!({"level": h.level, "alerts": h.alerts})),
    })
}
