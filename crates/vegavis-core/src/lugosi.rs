// SPDX-License-Identifier: GPL-3.0-only
//! Lugosi, Andreas's fleet control plane (github.com/xirtus/lugosi): every machine on
//! the mesh, its services and jobs. Vegavis reaches it two ways:
//!
//! - its tools (`GET /api/integrations/mcp/tools`, `POST /api/integrations/mcp/call`)
//!   join every chat like a tool server's: list devices and jobs read-only, start a job
//!   only after the person allows it;
//! - its service list (`GET /api/catalog/services`) finds model servers on the other
//!   machines (Zebra, Ollama, LM Studio, llama.cpp, vLLM) for the person to add as
//!   providers, so a chat on the x17 can use the big GPU box over the mesh.
//!
//! Pure: the program does the HTTP (with `Authorization: Bearer TOKEN`).
use crate::json::{self, obj, Value};
use crate::mcp::{self, McpTool};
use alloc::{format, string::String, vec::Vec};

pub const TOOLS_PATH: &str = "/api/integrations/mcp/tools";
pub const CALL_PATH: &str = "/api/integrations/mcp/call";
pub const SERVICES_PATH: &str = "/api/catalog/services";
pub const DEVICES_PATH: &str = "/api/devices";

/// Lugosi's tools as Vegavis tools named `SERVER__tool`: `read-only` ones run at once,
/// every other one asks the person.
pub fn tools(body: &str, server: &str) -> Result<Vec<McpTool>, String> {
    let v = json::parse(body.trim()).map_err(|_| String::from("Lugosi's tool list isn't JSON."))?;
    let list = v.get("tools").and_then(Value::as_array).ok_or_else(|| String::from("Lugosi sent no tool list."))?;
    // In MCP's shape, with Lugosi's safety level as the read-only hint.
    let shaped: Vec<Value> = list.iter().map(|t| {
        let read_only = t.str_of("safetyLevel") == "read-only";
        obj([
            ("name", t.str_of("name").into()), ("description", t.str_of("description").into()),
            ("inputSchema", t.get("inputSchema").cloned().unwrap_or_else(|| obj([("type", "object".into())]))),
            ("annotations", obj([("readOnlyHint", read_only.into())])),
        ])
    }).collect();
    Ok(mcp::tools_from(&obj([("tools", Value::Array(shaped))]), server).0)
}

/// The body of a call.
pub fn call_body(name: &str, arguments: &str) -> String {
    let args = json::parse(arguments.trim()).ok().filter(|a| matches!(a, Value::Object(_))).unwrap_or_else(|| Value::Object(Vec::new()));
    obj([("name", name.into()), ("arguments", args), ("calledBy", "vegavis".into())]).to_json()
}

/// A call's answer as text for the model, and whether it failed.
pub fn call_text(status: u16, body: &str) -> (String, bool) {
    let v = json::parse(body.trim()).unwrap_or(Value::Null);
    if status >= 400 {
        let e = v.get("error").map(|e| e.as_str().map(String::from).unwrap_or_else(|| e.to_json())).unwrap_or_else(|| body.trim().into());
        return (format!("Lugosi answered {status}: {e}"), true);
    }
    mcp::call_text(&v)
}

/// A model server Lugosi knows on another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelServer { pub name: String, pub url: String, pub device: String, pub online: bool }

/// Words and ports that mark a service as a model server.
const MARKS: [&str; 7] = ["zebra", "ollama", "lm-studio", "lmstudio", "llama", "vllm", "openai"];
const PORTS: [u64; 4] = [11434, 1234, 8000, 8080];

/// The model servers in Lugosi's service and device lists, with an OpenAI-style
/// address (`.../v1`) reachable over the mesh (the device's Tailscale address).
pub fn model_servers(services: &str, devices: &str) -> Vec<ModelServer> {
    let (Ok(s), d) = (json::parse(services.trim()), json::parse(devices.trim()).unwrap_or(Value::Null)) else { return Vec::new() };
    let devs = d.as_array().map(<[Value]>::to_vec).or_else(|| d.get("devices").and_then(Value::as_array).map(<[Value]>::to_vec)).unwrap_or_default();
    let list = s.as_array().map(<[Value]>::to_vec).or_else(|| s.get("services").and_then(Value::as_array).map(<[Value]>::to_vec)).unwrap_or_default();
    let mut out = Vec::new();
    for svc in &list {
        let tags: Vec<&str> = svc.get("tags").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let words = format!("{} {} {} {}", svc.str_of("name"), svc.str_of("role"), svc.str_of("description"), tags.join(" ")).to_ascii_lowercase();
        let port = svc.get("port").and_then(Value::as_u64);
        let ai = MARKS.iter().any(|m| words.contains(m)) || (words.contains("llm") || words.contains(" ai")) && port.is_some_and(|p| PORTS.contains(&p));
        if !ai { continue; }
        let dev = devs.iter().find(|x| x.str_of("id") == svc.str_of("deviceId"));
        let host = dev.map(|x| [x.str_of("tailscaleIp"), x.str_of("tailscaleName"), x.str_of("hostname")].into_iter().find(|h| !h.is_empty()).unwrap_or("")).unwrap_or("");
        let given = svc.str_of("url");
        let base = if !given.is_empty() { String::from(given.trim_end_matches('/')) } else if let (false, Some(p)) = (host.is_empty(), port) {
            format!("{}://{host}:{p}", if svc.str_of("protocol") == "https" { "https" } else { "http" })
        } else { continue };
        let url = if base.ends_with("/v1") { base } else { format!("{base}/v1") };
        if out.iter().any(|o: &ModelServer| o.url == url) { continue; }
        out.push(ModelServer {
            name: format!("{} on {}", svc.str_of("name"), dev.map(|x| x.str_of("displayName")).filter(|n| !n.is_empty()).unwrap_or(host)),
            url, device: dev.map(|x| x.str_of("displayName").into()).unwrap_or_default(),
            online: svc.str_of("status") == "online",
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_calls_and_model_servers() {
        let t = tools(r#"{"tools":[{"name":"lugosi.list_devices","description":"Devices","inputSchema":{"type":"object"},"safetyLevel":"read-only"},{"name":"lugosi.create_job","description":"Start a job","safetyLevel":"mutating"}]}"#, "lugosi").unwrap();
        assert_eq!(t.iter().map(|x| (x.tool.name.as_str(), x.original.as_str(), x.tool.risk.asks())).collect::<Vec<_>>(),
            alloc::vec![("lugosi__lugosi_list_devices", "lugosi.list_devices", false), ("lugosi__lugosi_create_job", "lugosi.create_job", true)]);
        assert_eq!(call_body("lugosi.list_jobs", r#"{"status":"queued"}"#), r#"{"name":"lugosi.list_jobs","arguments":{"status":"queued"},"calledBy":"vegavis"}"#);
        assert_eq!(call_text(200, r#"{"content":[{"type":"text","text":"3 devices"}]}"#), ("3 devices".into(), false));
        assert!(call_text(404, r#"{"error":"MCP tool not found or disabled"}"#).0.contains("not found"));

        let devices = r#"[{"id":"beau","displayName":"Beau 5090","tailscaleIp":"100.64.0.7"},{"id":"x17","displayName":"Alienware x17","hostname":"x17"}]"#;
        let services = r#"[{"name":"Ollama","deviceId":"beau","port":11434,"status":"online","role":"ai","tags":[]},
            {"name":"Grafana","deviceId":"beau","port":3000,"role":"monitor","tags":[]},
            {"name":"Zebra","deviceId":"x17","url":"http://x17:8080/v1","status":"offline","role":"llm","tags":["zebra"]}]"#;
        let m = model_servers(services, devices);
        assert_eq!(m, alloc::vec![
            ModelServer { name: "Ollama on Beau 5090".into(), url: "http://100.64.0.7:11434/v1".into(), device: "Beau 5090".into(), online: true },
            ModelServer { name: "Zebra on Alienware x17".into(), url: "http://x17:8080/v1".into(), device: "Alienware x17".into(), online: false },
        ]);
    }
}
