//! Read-only collection, deterministic triage and optional model review.
pub mod benchmark;
pub mod collect;
pub mod evaluate;
pub mod mcp;
pub mod model;
pub mod report;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub service: String,
    pub events: Vec<Event>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub id: String,
    pub service: String,
    pub seconds: i32,
    pub signal: Signal,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Signal {
    Http5xxPercent(f64),
    PoolUsedPercent(f64),
    PoolTimeout,
    Deployment,
    CrashLoop,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub key: &'static str,
    pub title: &'static str,
    pub evidence: [String; 3],
    pub next_check: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub schema_version: u8,
    pub service: String,
    pub assessment: &'static str,
    pub impact: Option<String>,
    pub hypotheses: Vec<Finding>,
    pub timeline: Vec<Event>,
    pub excluded_other_services: usize,
    pub review: Option<model::Review>,
}

const LOOKBACK: i64 = 300;

fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub fn investigate(mut snapshot: Snapshot) -> Result<Report, &'static str> {
    if !valid_id(&snapshot.service) || snapshot.events.is_empty() || snapshot.events.len() > 10_000
    {
        return Err("expected a service and 1–10000 events");
    }
    let mut ids = HashSet::new();
    for event in &snapshot.events {
        if !valid_id(&event.service) || !valid_id(&event.id) || !ids.insert(&event.id) {
            return Err("invalid service or event ID, or duplicate ID");
        }
        if let Signal::Http5xxPercent(v) | Signal::PoolUsedPercent(v) = event.signal
            && !(0.0..=100.0).contains(&v)
        {
            return Err("percentages must be between 0 and 100");
        }
    }
    let total = snapshot.events.len();
    snapshot.events.retain(|e| e.service == snapshot.service);
    if snapshot.events.is_empty() {
        return Err("no events for the selected service");
    }
    snapshot
        .events
        .sort_by(|a, b| (a.seconds, &a.id).cmp(&(b.seconds, &b.id)));
    let mut hypotheses = vec![];
    let impact = snapshot
        .events
        .iter()
        .find(|e| matches!(e.signal,Signal::Http5xxPercent(p) if p>=5.0));
    if let Some(alert) = impact {
        // Only use observations at or before the first breach, including the boundary.
        let window = || {
            snapshot.events.iter().rev().filter(|e| {
                (0..=LOOKBACK).contains(&(i64::from(alert.seconds) - i64::from(e.seconds)))
            })
        };
        let pool = window().find(|e| matches!(e.signal, Signal::PoolUsedPercent(_)));
        let timeout = window().find(|e| matches!(e.signal, Signal::PoolTimeout));
        if let (Some(sample), Some(log)) = (pool, timeout)
            && matches!(sample.signal,Signal::PoolUsedPercent(p) if p>=90.0)
        {
            hypotheses.push(Finding{
                key:"pool_saturation", title:"Database connection pool saturation",
                evidence:[sample.id.clone(),log.id.clone(),alert.id.clone()],
                next_check:"Compare pool wait time with query duration and active connections. Check whether slow queries are holding connections.",
            });
        }
        let deploy = window().find(|e| matches!(e.signal, Signal::Deployment));
        let crash = window().find(|e| matches!(e.signal, Signal::CrashLoop));
        if let (Some(release), Some(failure)) = (deploy, crash)
            && release.seconds < failure.seconds
        {
            hypotheses.push(Finding{
                key:"rollout_crash", title:"Crash loop following a deployment",
                evidence:[release.id.clone(),failure.id.clone(),alert.id.clone()],
                next_check:"Compare restart counts and startup logs for the old and new revisions. Verify the failing pods belong to the rollout.",
            });
        }
    }
    Ok(Report {
        schema_version: 1,
        service: snapshot.service,
        assessment: match hypotheses.len() {
            0 => "insufficient_evidence",
            1 => "hypothesis",
            _ => "competing_hypotheses",
        },
        impact: impact.map(|e| e.id.clone()),
        hypotheses,
        excluded_other_services: total - snapshot.events.len(),
        timeline: snapshot.events,
        review: None,
    })
}
