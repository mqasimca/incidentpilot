//! Replay captured Kubernetes and Prometheus observations without a cluster.
use incidentpilot::{Signal, Snapshot, investigate};
use std::fs::read;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn snapshot(case: &str, phase: &str) -> Result<Snapshot> {
    let path = format!("lab/evidence/{case}/{phase}.json");
    Ok(serde_json::from_slice(&read(path)?)?)
}

fn replay(case: &str, key: &str) -> Result {
    for phase in ["baseline", "recovered"] {
        let s = snapshot(case, phase)?;
        assert!(
            s.events
                .iter()
                .any(|e| e.seconds == 0 && matches!(e.signal, Signal::Http5xxPercent(0.0))),
            "{phase} must end healthy"
        );
        if phase == "baseline" {
            assert!(investigate(s)?.impact.is_none());
        }
    }
    let r = investigate(snapshot(case, "incident")?)?;
    assert_eq!(r.hypotheses.len(), 1);
    let finding = &r.hypotheses[0];
    assert_eq!(finding.key, key);
    let impact = r.impact.ok_or("expected HTTP breach")?;
    assert_eq!(finding.evidence[2], impact);
    for id in &finding.evidence {
        assert!(r.timeline.iter().any(|e| &e.id == id));
    }
    assert!(
        r.timeline
            .iter()
            .any(|e| e.seconds < 0 && matches!(e.signal, Signal::Http5xxPercent(0.0)))
    );
    assert!(
        r.timeline
            .iter()
            .any(|e| e.id == impact && matches!(e.signal, Signal::Http5xxPercent(100.0)))
    );
    Ok(())
}

#[test]
fn pool_exhaustion_and_rollback() -> Result {
    replay("pool", "pool_saturation")
}
#[test]
fn store_crash_and_rollback() -> Result {
    replay("crash", "rollout_crash")
}
