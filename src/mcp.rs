//! Stdio only. The tool accepts inline snapshots, never file paths or model options.
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

pub fn handle(msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let error = |code, message| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
    };
    if msg["jsonrpc"] != "2.0" || !msg["method"].is_string() {
        return error(-32600, "Invalid Request");
    }
    msg.get("id")?;
    let params = &msg["params"];
    let result = match msg["method"].as_str()? {
        "initialize" => {
            let protocol = params["protocolVersion"]
                .as_str()
                .filter(|v| matches!(*v, "2025-03-26" | "2025-06-18" | "2025-11-25"))
                .unwrap_or("2025-11-25");
            json!({"protocolVersion":protocol,"capabilities":{"tools":{}},"serverInfo":{"name":"incidentpilot","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => {
            json!({"tools":[{"name":"investigate","description":"Investigate a normalized service snapshot. Each event contains id, service, seconds and signal. Signals are deployment, crash_loop, pool_timeout, or an object with http5xx_percent or pool_used_percent.","annotations":{"readOnlyHint":true,"openWorldHint":false},
            "inputSchema":{"type":"object","additionalProperties":false,"required":["service","events"],"properties":{"service":{"type":"string"},"events":{"type":"array","minItems":1,"maxItems":10000,"items":{"type":"object","required":["id","service","seconds","signal"],"properties":{"id":{"type":"string"},"service":{"type":"string"},"seconds":{"type":"integer"},"signal":{"type":["string","object"]}}}}}}}]})
        }
        "tools/call" if params["name"] == "investigate" => {
            let Ok(input) = serde_json::from_value(params["arguments"].clone()) else {
                return error(-32602, "Invalid snapshot arguments");
            };
            match crate::investigate(input) {
                Ok(r) => {
                    json!({"content":[{"type":"text","text":json!(r).to_string()}],"structuredContent":r,"isError":false})
                }
                Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
            }
        }
        "tools/call" => return error(-32602, "Unknown tool"),
        _ => return error(-32601, "Method not found"),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub fn serve() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        if input
            .by_ref()
            .take(2_097_153)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.len() > 2_097_152 {
            return Err(io::Error::other("MCP line exceeds 2 MiB"));
        }
        let response = match serde_json::from_slice(&line) {
            Ok(msg) => handle(msg),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(v) = response {
            writeln!(output, "{v}")?;
            output.flush()?;
        }
    }
    Ok(())
}
