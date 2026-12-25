//! Fixed synthetic evaluation with an independent answer key.
use crate::investigate;
use serde_json::{Value, json};

pub fn run() -> Result<Value, Box<dyn std::error::Error>> {
    let pool = ("pool_saturation", ["m2", "l1", "m3"]);
    let rollout = ("rollout_crash", ["d1", "k1", "m3"]);
    let mut results = vec![];
    for (name, source, expected) in [
        ("pool", include_str!("../fixtures/pool.json"), vec![pool]),
        (
            "rollout",
            include_str!("../fixtures/rollout.json"),
            vec![rollout],
        ),
        (
            "competing",
            include_str!("../fixtures/competing.json"),
            vec![pool, rollout],
        ),
        (
            "inconclusive",
            include_str!("../fixtures/inconclusive.json"),
            vec![],
        ),
    ] {
        let start = std::time::Instant::now();
        let r = investigate(serde_json::from_str(source)?)?;
        let elapsed = start.elapsed().as_micros();
        let exact = r.hypotheses.len() == expected.len()
            && expected.iter().all(|(k, ids)| {
                r.hypotheses
                    .iter()
                    .any(|h| h.key == *k && h.evidence == *ids)
            });
        results.push(json!({"scenario":name,"exact_match":exact,"microseconds":elapsed,"actual":r.hypotheses,"expected":expected}));
    }
    let passed = results.iter().filter(|r| r["exact_match"] == true).count();
    Ok(json!({"mode":"synthetic_rules","passed":passed,"total":results.len(),"cases":results}))
}
