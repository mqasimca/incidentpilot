use incidentpilot::{collect, investigate};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Command, Stdio},
};
type Result = std::result::Result<(), Box<dyn std::error::Error>>;
const BIN: &str = env!("CARGO_BIN_EXE_incidentpilot");

#[test]
fn collect_and_correlate_without_leaking_raw_data() -> Result {
    let server = TcpListener::bind("127.0.0.1:0")?;
    let port = server.local_addr()?.port();
    let worker = std::thread::spawn(move || -> std::io::Result<()> {
        let metric = |values: Value| json!({"status":"success","data":{"resultType":"matrix","result":[{"metric":{"namespace":"shop","service":"checkout"},"values":values}]}});
        let backoff = |uid: &str| json!({"reason":"BackOff","involvedObject":{"uid":uid},"message":"Back-off restarting failed container private","lastTimestamp":"1970-01-01T00:16:20Z"});
        for (needle, v) in [
            (
                "incidentpilot_http_5xx_percent",
                metric(json!([[1000, "12"]])),
            ),
            (
                "incidentpilot_pool_used_percent",
                metric(json!([[950, "97"]])),
            ),
            ("incidentpilot_pool_timeouts", metric(json!([[995, "1"]]))),
            (
                "/shop/deployments/checkout",
                json!({"metadata":{"uid":"deployment-uid"}}),
            ),
            (
                "/shop/replicasets?",
                json!({"items":[{"metadata":{"uid":"rs","creationTimestamp":"1970-01-01T00:15:00Z","ownerReferences":[{"controller":true,"kind":"Deployment","uid":"deployment-uid"}]}}]}),
            ),
            (
                "/shop/pods?",
                json!({"items":[{"metadata":{"uid":"pod","ownerReferences":[{"controller":true,"kind":"ReplicaSet","uid":"rs"}]}}]}),
            ),
            (
                "/shop/events?",
                json!({"items":[backoff("other"),backoff("pod")]}),
            ),
        ] {
            let (mut stream, _) = server.accept()?;
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            reader.read_line(&mut request)?;
            assert!(request.starts_with("GET ") && request.contains(needle));
            for line in reader.lines() {
                if line?.is_empty() {
                    break;
                }
            }
            let body = v.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )?;
        }
        Ok(())
    });
    let s = collect::snapshot("checkout".into(), "shop", port, Some(port), 1000)?;
    worker.join().map_err(|_| "mock failed")??;
    assert_eq!(s.events.len(), 5);
    let text = serde_json::to_string(&s)?;
    assert!(!text.contains("private") && !text.contains("deployment-uid"));
    assert_eq!(investigate(s)?.assessment, "competing_hypotheses");
    Ok(())
}

#[test]
fn reject_invalid_source_names() {
    assert!(collect::snapshot("bad/service".into(), "shop", 1, None, 1000).is_err());
}

#[test]
fn hosted_review_requires_consent() -> Result {
    for p in ["openai", "anthropic"] {
        let output = Command::new(BIN)
            .args(["fixtures/pool.json", "--model", "example", "--provider", p])
            .output()?;
        assert!(!output.status.success());
        assert!(String::from_utf8(output.stderr)?.contains("--allow-remote"));
    }
    Ok(())
}

#[test]
fn evaluation_is_offline() -> Result {
    let out = Command::new(BIN).arg("eval").output()?;
    assert!(out.status.success());
    let score: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(score["passed"], 4);
    Ok(())
}

#[test]
fn mcp_session_is_read_only() -> Result {
    let mut process = Command::new(BIN)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = process.stdin.take().ok_or("stdin")?;
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/pool.json"))?;
    for msg in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"investigate","arguments":fixture}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"investigate","arguments":{"path":"fixtures/pool.json"}}}),
    ] {
        writeln!(input, "{msg}")?;
    }
    drop(input);
    let output = process.wait_with_output()?;
    assert!(output.status.success());
    let responses: Vec<Value> = String::from_utf8(output.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    assert_eq!(responses.len(), 4);
    assert_eq!(responses[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        responses[1]["result"]["tools"][0]["annotations"]["readOnlyHint"],
        true
    );
    assert_eq!(
        responses[2]["result"]["structuredContent"]["hypotheses"][0]["key"],
        "pool_saturation"
    );
    assert_eq!(responses[3]["error"]["code"], -32602);
    Ok(())
}
