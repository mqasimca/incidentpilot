use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
};
type Result = std::result::Result<(), Box<dyn std::error::Error>>;
const BIN: &str = env!("CARGO_BIN_EXE_incidentpilot");

#[test]
fn rules_match_all_cases_without_keys() -> Result {
    let output = Command::new(BIN)
        .args(["bench", "--rounds", "2"])
        .output()?;
    assert!(output.status.success());
    let score: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(score["total"], 16);
    assert_eq!(score["exact"], 16);
    assert_eq!(score["correct_with_exact_citations"], 8);
    assert_eq!(score["provider"], "rules");
    assert!(score["estimated_usd"].is_null());
    Ok(())
}

#[test]
fn remote_consent_and_limits_are_checked_before_network() -> Result {
    for provider in ["openai", "anthropic"] {
        let res = Command::new(BIN)
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .args(["bench", "--provider", provider, "--model", "example"])
            .output()?;
        assert!(!res.status.success());
        assert!(String::from_utf8(res.stderr)?.contains("--allow-remote"));
    }
    for args in [
        vec!["--rounds", "0"],
        vec!["--rounds", "11"],
        vec!["--provider", "local"],
        vec!["--model", "x"],
        vec!["--provider", "local", "--model", "x", "--input-rate", "1"],
        vec![
            "--provider",
            "local",
            "--model",
            "x",
            "--input-rate",
            "NaN",
            "--output-rate",
            "1",
        ],
    ] {
        assert!(
            !Command::new(BIN)
                .arg("bench")
                .args(args)
                .output()?
                .status
                .success()
        );
    }
    Ok(())
}

#[test]
fn blind_requests_and_malformed_responses() -> Result {
    let server = TcpListener::bind("127.0.0.1:0")?;
    let port = server.local_addr()?.port().to_string();
    let worker = std::thread::spawn(move || -> std::io::Result<()> {
        for index in 0..8 {
            let (mut stream, _) = server.accept()?;
            let mut reader = BufReader::new(&stream);
            let mut len = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().map_err(std::io::Error::other)?;
                }
            }
            let mut request = vec![0; len];
            reader.read_exact(&mut request)?;
            let input: Value = serde_json::from_slice(&request)?;
            let payload = input["messages"][1]["content"]
                .as_str()
                .ok_or_else(|| std::io::Error::other("no timeline"))?;
            for private in [
                "checkout",
                "expected",
                "pool_saturation",
                "release_",
                "hypotheses",
                "abstain",
                "http_5xx_percent_",
            ] {
                assert!(!payload.contains(private));
            }
            let answer = match index {
                0 => r#"{"choice":"pool_saturation","evidence":["e6","e4","e5"]}"#,
                1 => r#"{"choice":"rollout_crash","evidence":["e1","e1","e1"]}"#,
                2 => "do not echo this text",
                3 => r#"{"choice":"abstain","evidence":["e9"]}"#,
                _ => r#"{"choice":"abstain","evidence":[]}"#,
            };
            let body=json!({"choices":[{"message":{"content":answer}}],"usage":{"prompt_tokens":100,"completion_tokens":25}}).to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )?;
        }
        Ok(())
    });
    let output = Command::new(BIN)
        .args([
            "bench",
            "--provider",
            "local",
            "--model",
            "stub",
            "--port",
            &port,
            "--input-rate",
            "1",
            "--output-rate",
            "2",
        ])
        .output()?;
    assert!(!output.stdout.is_empty());
    worker.join().map_err(|_| "stub failed")??;
    assert!(!output.status.success());
    let score: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(score["invalid_responses"], 2);
    assert_eq!(score["correct"], 4);
    assert_eq!(score["exact"], 3);
    assert_eq!(score["input_tokens"], 800);
    assert_eq!(score["output_tokens"], 200);
    assert_eq!(score["estimated_usd"], json!(0.0012));
    assert!(!score.to_string().contains("do not echo"));
    Ok(())
}
