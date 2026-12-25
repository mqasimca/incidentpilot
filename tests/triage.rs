use incidentpilot::{
    Signal, Snapshot, investigate,
    model::{Review, validate},
    report,
};
use std::process::Command;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
fn fixture(name: &str) -> Result<Snapshot> {
    Ok(serde_json::from_slice(&std::fs::read(format!(
        "fixtures/{name}.json"
    ))?)?)
}

#[test]
fn scenarios_and_exact_citations() -> Result {
    for (name, expected) in [
        ("pool", vec![("pool_saturation", ["m2", "l1", "m3"])]),
        ("rollout", vec![("rollout_crash", ["d1", "k1", "m3"])]),
        (
            "competing",
            vec![
                ("pool_saturation", ["m2", "l1", "m3"]),
                ("rollout_crash", ["d1", "k1", "m3"]),
            ],
        ),
        ("inconclusive", vec![]),
    ] {
        let mut input = fixture(name)?;
        input.events.reverse();
        let r = investigate(input)?;
        assert_eq!(r.excluded_other_services, 1);
        assert_eq!(r.hypotheses.len(), expected.len(), "{name}");
        for (f, (key, ids)) in r.hypotheses.iter().zip(expected) {
            assert_eq!(f.key, key);
            assert_eq!(f.evidence, ids);
        }
        assert_eq!(
            serde_json::to_value(r)?,
            serde_json::to_value(investigate(fixture(name)?)?)?
        );
    }
    Ok(())
}

#[test]
fn boundary_is_inclusive_and_stale_events_are_ignored() -> Result {
    for (t, count) in [(-300, 1), (-301, 0), (i32::MIN, 0), (1, 0)] {
        let mut s = fixture("pool")?;
        s.events[2].seconds = t;
        s.events[2].signal = Signal::PoolUsedPercent(90.);
        s.events[4].signal = Signal::Http5xxPercent(5.);
        assert_eq!(investigate(s)?.hypotheses.len(), count);
    }
    Ok(())
}
#[test]
fn recovery_supersedes_high_usage() -> Result {
    let mut s = fixture("pool")?;
    s.events[0].signal = Signal::PoolUsedPercent(99.);
    s.events[2].signal = Signal::PoolUsedPercent(40.);
    assert!(investigate(s)?.hypotheses.is_empty());
    Ok(())
}
#[test]
fn unrelated_release_cannot_explain_crash() -> Result {
    let mut s = fixture("rollout")?;
    s.events[2].service = "catalog".into();
    assert!(investigate(s)?.hypotheses.is_empty());
    Ok(())
}
#[test]
fn no_breach_no_hypothesis() -> Result {
    let mut s = fixture("pool")?;
    s.events.pop();
    let r = investigate(s)?;
    assert!(r.impact.is_none() && r.hypotheses.is_empty());
    Ok(())
}
#[test]
fn reject_bad_data() -> Result {
    for bad in ["", "a b", "<script>", "m1"] {
        let mut s = fixture("pool")?;
        s.events[2].id = bad.into();
        assert!(investigate(s).is_err());
    }
    let mut s = fixture("pool")?;
    s.events[2].signal = Signal::PoolUsedPercent(101.);
    assert!(investigate(s).is_err());
    Ok(())
}
#[test]
fn model_must_use_exact_evidence_or_abstain() -> Result {
    let r = investigate(fixture("pool")?)?;
    let correct = r.hypotheses[0].evidence.to_vec();
    for (key, ids, valid) in [
        ("pool_saturation", correct.clone(), true),
        ("pool_saturation", vec!["fake".into()], false),
        ("rollout_crash", correct.clone(), false),
        ("abstain", correct, false),
        ("abstain", vec![], true),
    ] {
        assert_eq!(
            validate(
                &r,
                Review {
                    choice: key.into(),
                    evidence: ids
                }
            )
            .is_ok(),
            valid
        );
    }
    assert!(
        serde_json::from_str::<Review>(r#"{"choice":"abstain","evidence":[],"execute":true}"#)
            .is_err()
    );
    Ok(())
}
#[test]
fn report_links_and_escaping() -> Result {
    let mut r = investigate(fixture("competing")?)?;
    r.service = "<script>".into();
    let html = report::html(&r);
    assert!(!html.contains("<script>"));
    for id in r.hypotheses.iter().flat_map(|f| &f.evidence) {
        assert!(html.contains(&format!("href=\"#ev-{id}\"")));
        assert!(html.contains(&format!("id=\"ev-{id}\"")));
    }
    Ok(())
}
#[test]
fn cli_skips_model_without_evidence() -> Result {
    let output = Command::new(env!("CARGO_BIN_EXE_incidentpilot"))
        .args([
            "fixtures/inconclusive.json",
            "--format",
            "json",
            "--model",
            "missing",
            "--port",
            "1",
        ])
        .output()?;
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["assessment"], "insufficient_evidence");
    assert!(report["review"].is_null());
    Ok(())
}
