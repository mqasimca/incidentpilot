//! Read-only adapters for local Prometheus and kubectl proxy.
use crate::{Event, Signal, Snapshot};
use chrono::DateTime;
use reqwest::blocking::Client;
use serde_json::Value;
use std::{io::Read, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn get(client: &Client, port: u16, path: &str, params: &[(&str, &str)]) -> Result<Value> {
    let response = client
        .get(format!("http://127.0.0.1:{port}{path}"))
        .query(params)
        .send()?;
    if !response.status().is_success() {
        return Err(format!("GET {path} returned {}", response.status()).into());
    }
    let mut bytes = vec![];
    response.take(8_388_609).read_to_end(&mut bytes)?;
    if bytes.len() > 8_388_608 {
        return Err("collector response exceeds 8 MiB".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn metrics(client: &Client, port: u16, ns: &str, service: &str, end: i64) -> Result<Vec<Event>> {
    let mut out = vec![];
    for metric in ["http_5xx_percent", "pool_used_percent", "pool_timeouts"] {
        let query = format!("incidentpilot_{metric}{{namespace=\"{ns}\",service=\"{service}\"}}");
        let data = get(
            client,
            port,
            "/api/v1/query_range",
            &[
                ("query", &query),
                ("start", &(end - 600).to_string()),
                ("end", &end.to_string()),
                ("step", "15"),
            ],
        )?;
        if data["status"] != "success"
            || data["data"]["resultType"] != "matrix"
            || data
                .get("warnings")
                .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
        {
            return Err("incomplete Prometheus response".into());
        }
        let series = data["data"]["result"]
            .as_array()
            .ok_or("invalid range result")?;
        if series.is_empty() && metric != "http_5xx_percent" {
            continue;
        }
        if series.len() != 1 {
            return Err(format!("expected a single {metric} series").into());
        }
        let labels = &series[0]["metric"];
        if labels["service"] != service || labels["namespace"] != ns {
            return Err("unexpected series labels".into());
        }
        let values = series[0]["values"].as_array().ok_or("missing samples")?;
        if metric == "http_5xx_percent" && values.is_empty() {
            return Err("no HTTP samples".into());
        }
        for pair in values {
            let ts = pair[0].as_f64().ok_or("missing timestamp")?;
            if ts.fract() != 0.0 || ts < (end - 600) as f64 || ts > end as f64 {
                return Err("unexpected sample timestamp".into());
            }
            let seconds = (ts as i64 - end) as i32;
            let v = pair[1].as_str().ok_or("missing sample")?.parse::<f64>()?;
            if !v.is_finite() || v < 0.0 {
                return Err("invalid metric".into());
            }
            let signal = match metric {
                "http_5xx_percent" => Signal::Http5xxPercent(v),
                "pool_used_percent" => Signal::PoolUsedPercent(v),
                _ if v > 0.0 => Signal::PoolTimeout,
                _ => continue,
            };
            out.push(Event {
                id: format!("{metric}_{}", seconds.unsigned_abs()),
                service: service.into(),
                seconds,
                signal,
            });
        }
    }
    Ok(out)
}

fn items(v: &Value) -> Result<&[Value]> {
    if v["metadata"]["continue"]
        .as_str()
        .is_some_and(|v| !v.is_empty())
    {
        return Err("partial Kubernetes list".into());
    }
    Ok(v["items"].as_array().ok_or("invalid Kubernetes list")?)
}

fn relative(v: &Value, end: i64) -> Result<Option<i32>> {
    let ts =
        DateTime::parse_from_rfc3339(v.as_str().ok_or("missing event timestamp")?)?.timestamp();
    Ok((end - 600..=end).contains(&ts).then_some((ts - end) as i32))
}

fn kubernetes(
    client: &Client,
    port: u16,
    ns: &str,
    svc: &str,
    end: i64,
    out: &mut Vec<Event>,
) -> Result<()> {
    let apps = format!("/apis/apps/v1/namespaces/{ns}");
    let deployment = get(client, port, &format!("{apps}/deployments/{svc}"), &[])?;
    let uid = deployment["metadata"]["uid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing deployment UID")?;
    let label = format!("app.kubernetes.io/name={svc}");
    let sets = get(
        client,
        port,
        &format!("{apps}/replicasets"),
        &[("labelSelector", &label)],
    )?;
    let mut owners = std::collections::HashSet::new();
    for rs in items(&sets)? {
        let meta = &rs["metadata"];
        if !meta["ownerReferences"].as_array().is_some_and(|a| {
            a.iter()
                .any(|o| o["kind"] == "Deployment" && o["uid"] == uid && o["controller"] == true)
        }) {
            continue;
        }
        owners.insert(meta["uid"].as_str().ok_or("missing ReplicaSet UID")?);
        if let Some(seconds) = relative(&meta["creationTimestamp"], end)? {
            out.push(Event {
                id: format!("release_{}", out.len()),
                service: svc.into(),
                seconds,
                signal: Signal::Deployment,
            });
        }
    }
    let api = format!("/api/v1/namespaces/{ns}");
    let pods = get(
        client,
        port,
        &format!("{api}/pods"),
        &[("labelSelector", &label)],
    )?;
    let mut pod_ids = std::collections::HashSet::new();
    for pod in items(&pods)? {
        let m = &pod["metadata"];
        if m["ownerReferences"].as_array().is_some_and(|a| {
            a.iter().any(|o| {
                o["kind"] == "ReplicaSet"
                    && o["controller"] == true
                    && o["uid"].as_str().is_some_and(|id| owners.contains(id))
            })
        }) {
            pod_ids.insert(m["uid"].as_str().ok_or("missing pod UID")?);
        }
    }
    let events = get(
        client,
        port,
        &format!("{api}/events"),
        &[("fieldSelector", "involvedObject.kind=Pod,reason=BackOff")],
    )?;
    for ev in items(&events)? {
        if ev["reason"] != "BackOff"
            || !ev["involvedObject"]["uid"]
                .as_str()
                .is_some_and(|id| pod_ids.contains(id))
            || !ev["message"]
                .as_str()
                .is_some_and(|m| m.contains("restarting failed container"))
        {
            continue;
        }
        let ts = [
            &ev["series"]["lastObservedTime"],
            &ev["lastTimestamp"],
            &ev["eventTime"],
        ]
        .into_iter()
        .find(|t| t.is_string())
        .ok_or("missing BackOff timestamp")?;
        if let Some(seconds) = relative(ts, end)? {
            out.push(Event {
                id: format!("restart_{}", out.len()),
                service: svc.into(),
                seconds,
                signal: Signal::CrashLoop,
            });
        }
    }
    Ok(())
}

pub fn snapshot(
    service: String,
    namespace: &str,
    port: u16,
    kube: Option<u16>,
    end: i64,
) -> Result<Snapshot> {
    for name in [service.as_str(), namespace] {
        if !(1..=63).contains(&name.len())
            || name.starts_with('-')
            || name.ends_with('-')
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err("use lowercase DNS labels for service and namespace".into());
        }
    }
    if !(600..=253402300799).contains(&end) {
        return Err("invalid Unix end time".into());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut events = metrics(&client, port, namespace, &service, end)?;
    if let Some(k) = kube {
        kubernetes(&client, k, namespace, &service, end, &mut events)?;
    }
    let report = crate::investigate(Snapshot { service, events })?;
    Ok(Snapshot {
        service: report.service,
        events: report.timeline,
    })
}
