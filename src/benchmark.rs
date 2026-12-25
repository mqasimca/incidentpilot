//! Blind replay. Only normalized signals, relative times and aliases enter the prompt.
use crate::{
    Event, Signal, Snapshot, investigate,
    model::{self, Provider, Review},
};
use serde_json::{Value, json};
use std::time::Instant;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(clap::Args)]
pub struct Options {
    /// Omit to run only the offline rules baseline
    #[arg(long, requires = "model")]
    pub provider: Option<Provider>,
    #[arg(long, requires = "provider")]
    pub model: Option<String>,
    #[arg(long, requires = "model")]
    pub port: Option<u16>,
    /// Permit 8 hosted requests per round, using only bundled cases
    #[arg(long, requires = "provider")]
    pub allow_remote: bool,
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u8).range(1..=10))]
    pub rounds: u8,
    /// USD per million input tokens, optional
    #[arg(long,requires_all=["output_rate","model"])]
    pub input_rate: Option<f64>,
    /// USD per million output tokens, optional
    #[arg(long,requires_all=["input_rate","model"])]
    pub output_rate: Option<f64>,
}

const INSTRUCTIONS: &str = r#"Classify this service timeline using only the following rules. Reply with a single JSON object containing "choice" and "evidence" (a list of event ID strings). No markdown. Find the earliest http5xx_percent >= 5. Only use events from 300 seconds before that breach through the breach itself. For pool_saturation require the latest pool_used_percent >= 90 and a pool_timeout. Cite exactly those two events plus the breach. For rollout_crash require a crash_loop strictly after the latest deployment. Cite exactly that deployment, crash_loop and breach. If there is no breach or no complete match reply {"choice":"abstain","evidence":[]}."#;

const POOL: &str = include_str!("../lab/evidence/pool/incident.json");
const CRASH: &str = include_str!("../lab/evidence/crash/incident.json");
const HEALTHY: &str = include_str!("../lab/evidence/pool/baseline.json");
const RESTORED: &str = include_str!("../lab/evidence/crash/recovered.json");

struct Case {
    name: &'static str,
    snapshot: Snapshot,
    expected: &'static str,
    evidence: Vec<&'static str>,
}

impl Case {
    fn aliases(&mut self) -> Result<Vec<String>> {
        let mut gold = vec![];
        for (i, event) in self.snapshot.events.iter_mut().enumerate() {
            let alias = format!("e{i}");
            if self.evidence.contains(&event.id.as_str()) {
                gold.push(alias.clone());
            }
            event.id = alias;
        }
        if gold.len() != self.evidence.len() {
            return Err("stale answer key".into());
        }
        gold.sort();
        Ok(gold)
    }
}

fn cases() -> Result<Vec<Case>> {
    let mut cases = vec![];
    for (name, input, expected) in [
        ("pool", POOL, "pool_saturation"),
        ("crash", CRASH, "rollout_crash"),
        ("healthy", HEALTHY, "abstain"),
        ("recovered", RESTORED, "abstain"),
        ("missing_timeout", POOL, "abstain"),
        ("late_restart", CRASH, "abstain"),
        ("pool_with_late_restart", POOL, "pool_saturation"),
        ("crash_with_timeout", CRASH, "rollout_crash"),
    ] {
        let mut snapshot: Snapshot = serde_json::from_str(input)?;
        let events = &mut snapshot.events;
        match name {
            "missing_timeout" => events.retain(|e| !matches!(e.signal, Signal::PoolTimeout)),
            "late_restart" => {
                for e in events
                    .iter_mut()
                    .filter(|e| matches!(e.signal, Signal::CrashLoop))
                {
                    e.seconds = 1;
                }
            }
            "pool_with_late_restart" | "crash_with_timeout" => {
                let late = name == "pool_with_late_restart";
                events.push(Event {
                    id: "extra".into(),
                    service: snapshot.service.clone(),
                    seconds: if late { 1 } else { -1 },
                    signal: if late {
                        Signal::CrashLoop
                    } else {
                        Signal::PoolTimeout
                    },
                });
            }
            _ => {}
        }
        events.sort_by_key(|e| e.seconds);
        let evidence = match expected {
            "pool_saturation" => vec![
                "pool_used_percent_0",
                "pool_timeouts_0",
                "http_5xx_percent_0",
            ],
            "rollout_crash" => vec!["release_5", "restart_6", "http_5xx_percent_0"],
            _ => vec![],
        };
        cases.push(Case {
            name,
            snapshot,
            expected,
            evidence,
        });
    }
    Ok(cases)
}

fn blind(snapshot: &Snapshot) -> String {
    let events: Vec<_> = snapshot
        .events
        .iter()
        .enumerate()
        .map(|(i, e)| {
            json!({
                "id":format!("e{i}"),"seconds":e.seconds,"signal":e.signal
            })
        })
        .collect();
    json!({"timeline":events}).to_string()
}

fn rules(snapshot: Snapshot) -> Result<Review> {
    let report = investigate(snapshot)?;
    Ok(match report.hypotheses.as_slice() {
        [] => Review {
            choice: "abstain".into(),
            evidence: vec![],
        },
        [one] => Review {
            choice: one.key.into(),
            evidence: one.evidence.to_vec(),
        },
        _ => return Err("ambiguous benchmark case".into()),
    })
}

fn usage(v: &Value) -> Option<(u64, u64)> {
    let u = &v["usage"];
    let input = u["input_tokens"]
        .as_u64()
        .or_else(|| u["prompt_tokens"].as_u64())?;
    let output = u["output_tokens"]
        .as_u64()
        .or_else(|| u["completion_tokens"].as_u64())?;
    let input = input
        .checked_add(u["cache_read_input_tokens"].as_u64().unwrap_or(0))?
        .checked_add(u["cache_creation_input_tokens"].as_u64().unwrap_or(0))?;
    Some((input, output))
}

fn percentile(times: &[f64], p: usize) -> f64 {
    times[(p * times.len()).div_ceil(100) - 1]
}

fn normalize(answer: Option<Review>, n_events: usize) -> (String, Vec<String>) {
    if let Some(mut a) = answer
        && matches!(
            a.choice.as_str(),
            "pool_saturation" | "rollout_crash" | "abstain"
        )
        && a.evidence.iter().all(|id| {
            id.strip_prefix('e')
                .and_then(|s| s.parse::<usize>().ok())
                .is_some_and(|i| i < n_events && *id == format!("e{i}"))
        })
    {
        a.evidence.sort();
        return (a.choice, a.evidence);
    }
    ("invalid".to_owned(), Vec::new())
}

pub fn run(o: &Options) -> Result<Value> {
    if matches!(o.provider, Some(Provider::Openai | Provider::Anthropic))
        && (!o.allow_remote || o.port.is_some())
    {
        return Err("hosted benchmark requires --allow-remote and no --port".into());
    }
    if !(1..=10).contains(&o.rounds)
        || [o.input_rate, o.output_rate]
            .into_iter()
            .flatten()
            .any(|x| !x.is_finite() || x < 0.0)
    {
        return Err("invalid rounds or prices".into());
    }
    let mut rows = vec![];

    for round in 1..=o.rounds {
        for mut case in cases()? {
            let gold = case.aliases()?;
            let n_events = case.snapshot.events.len();
            let start = Instant::now();
            let (answer, tokens) = match (o.provider, &o.model) {
                (Some(provider), Some(name)) => {
                    let envelope = model::send(
                        (INSTRUCTIONS, blind(&case.snapshot)),
                        name,
                        o.port.unwrap_or(8080),
                        provider,
                    )?;
                    (model::decode(provider, &envelope).ok(), usage(&envelope))
                }
                (None, None) => (Some(rules(case.snapshot)?), None),
                _ => return Err("specify both --provider and --model".into()),
            };
            let micros = start.elapsed().as_nanos() as f64 / 1000.0;
            let (choice, evidence) = normalize(answer, n_events);
            let correct = choice == case.expected;
            let exact = correct && evidence == gold;
            rows.push(json!({"case":case.name,"round":round,"expected":case.expected,"expected_ids":gold,
                "choice":choice,"cited_ids":evidence,"correct":correct,"exact":exact,"latency_us":micros,
                "input_tokens":tokens.map(|t|t.0),"output_tokens":tokens.map(|t|t.1)}));
        }
    }
    summarize(rows, o)
}

fn summarize(rows: Vec<Value>, o: &Options) -> Result<Value> {
    let mut times = Vec::new();
    let mut totals = Some((0u64, 0u64));
    for row in &rows {
        let latency = row["latency_us"]
            .as_f64()
            .filter(|v| *v >= 0.0)
            .ok_or("invalid latency")?;
        times.push(latency);
        let tokens = row["input_tokens"]
            .as_u64()
            .zip(row["output_tokens"].as_u64());
        totals = totals
            .zip(tokens)
            .and_then(|((a, b), (c, d))| Some((a.checked_add(c)?, b.checked_add(d)?)));
    }
    times.sort_unstable_by(f64::total_cmp);
    let count = |key: &str, value: Value| rows.iter().filter(|r| r[key] == value).count();
    let price = totals
        .zip(o.input_rate.zip(o.output_rate))
        .map(|((i, o), (a, b))| (i as f64 * a + o as f64 * b) / 1e6);
    if price.is_some_and(|v| !v.is_finite() || v < 0.0) {
        return Err("invalid estimated cost".into());
    }
    let positive = rows.iter().filter(|r| r["expected"] != "abstain").count();
    let cited = rows
        .iter()
        .filter(|r| r["expected"] != "abstain" && r["exact"] == true)
        .count();
    Ok(
        json!({"suite":"checkout-v1","provider":o.provider.map_or(json!("rules"),|p|json!(p)),
        "model":o.model,"rounds":o.rounds,"total":rows.len(),"correct":count("correct",json!(true)),
        "exact":count("exact",json!(true)),"invalid_responses":count("choice",json!("invalid")),
        "positive_cases":positive,"correct_with_exact_citations":cited,
        "latency_us":{"p50":percentile(&times,50),"p95":percentile(&times,95)},
        "input_tokens":totals.map(|t|t.0),"output_tokens":totals.map(|t|t.1),
        "input_usd_per_million":o.input_rate,"output_usd_per_million":o.output_rate,
        "estimated_usd":price,"results":rows}),
    )
}

/// Check the case sequence and recompute scores from the stored answers.
/// This validates internal consistency, not the identity of the model server.
fn verify(v: Value) -> Result<Value> {
    use clap::ValueEnum;
    let rounds = v["rounds"]
        .as_u64()
        .filter(|r| (1..=10).contains(r))
        .ok_or("invalid rounds")? as u8;
    let provider = match v["provider"].as_str().ok_or("missing provider")? {
        "rules" => None,
        name => Some(Provider::from_str(name, false)?),
    };
    let options = Options {
        provider,
        model: v["model"].as_str().map(String::from),
        rounds,
        input_rate: v["input_usd_per_million"].as_f64(),
        output_rate: v["output_usd_per_million"].as_f64(),
        allow_remote: false,
        port: None,
    };
    if options.model.is_some() != provider.is_some() {
        return Err("missing model or provider".into());
    }
    let rows = v["results"].as_array().ok_or("missing results")?;
    let mut iter = rows.iter();
    for round in 1..=rounds {
        for mut case in cases()? {
            let gold = case.aliases()?;
            let row = iter.next().ok_or("missing case")?;
            let answer = Review {
                choice: serde_json::from_value(row["choice"].clone())?,
                evidence: serde_json::from_value(row["cited_ids"].clone())?,
            };
            let (choice, ids) = normalize(Some(answer), case.snapshot.events.len());
            if row["choice"] != choice || row["cited_ids"] != json!(ids) {
                return Err("invalid recorded decision or evidence".into());
            }
            let correct = row["choice"] == case.expected;
            let exact = correct && row["cited_ids"] == json!(gold);
            if row["round"] != round
                || row["case"] != case.name
                || row["expected"] != case.expected
                || row["expected_ids"] != json!(gold)
                || row["correct"] != correct
                || row["exact"] != exact
            {
                return Err("case or score mismatch".into());
            }
        }
    }
    if iter.next().is_some() {
        return Err("unexpected extra case".into());
    }
    let result = summarize(rows.clone(), &options)?;
    if result != v {
        return Err("benchmark summary mismatch".into());
    }
    Ok(result)
}

pub fn compare(paths: &[std::path::PathBuf]) -> Result<String> {
    use std::fmt::Write;
    use std::io::Read;
    let mut table = String::from(
        "| Provider / model | Correct | Exact incl. abstentions | Exact on positives | p50 (ms) | p95 (ms) | Est. USD |\n| --- | ---: | ---: | ---: | ---: | ---: | ---: |\n",
    );
    for path in paths {
        let file = std::fs::File::open(path)?;
        let mut bytes = vec![];
        file.take(1_048_577).read_to_end(&mut bytes)?;
        if bytes.len() > 1_048_576 {
            return Err("report exceeds 1 MiB".into());
        }
        let v = verify(serde_json::from_slice(&bytes)?)?;
        let model = v["model"].as_str().unwrap_or("offline");
        if !model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:/ ".contains(c))
        {
            return Err("unsupported model label for Markdown".into());
        }
        let latency = |k: &str| v["latency_us"][k].as_f64().unwrap_or_default() / 1000.;
        let cost = v["estimated_usd"]
            .as_f64()
            .map_or_else(|| "—".into(), |x| format!("{x:.6}"));
        writeln!(
            table,
            "| {} / {model} | {}/{} | {}/{} | {}/{} | {:.5} | {:.5} | {cost} |",
            v["provider"].as_str().unwrap_or_default(),
            v["correct"],
            v["total"],
            v["exact"],
            v["total"],
            v["correct_with_exact_citations"],
            v["positive_cases"],
            latency("p50"),
            latency("p95")
        )?;
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_wrong_model_decisions_through_review_guard() -> Result<()> {
        for saved in [
            include_str!("../docs/benchmarks/Q4.json"),
            include_str!("../docs/benchmarks/Q5.json"),
        ] {
            let result = verify(serde_json::from_str(saved)?)?;
            let rows = result["results"].as_array().ok_or("missing rows")?;
            let mut blocked = 0;
            for row in rows.iter().filter(|r| r["correct"] == false) {
                let mut case = cases()?
                    .into_iter()
                    .find(|c| row["case"] == c.name)
                    .ok_or("unknown case")?;
                case.aliases()?;
                let report = investigate(case.snapshot)?;
                let review = Review {
                    choice: serde_json::from_value(row["choice"].clone())?,
                    evidence: serde_json::from_value(row["cited_ids"].clone())?,
                };
                // Normal review requires ordered evidence. These choices fail even
                // before considering order because their proposed key isn't supported.
                assert!(report.hypotheses.iter().all(|h| h.key != review.choice));
                assert!(model::validate(&report, review).is_err());
                blocked += 1;
            }
            assert_eq!(blocked, 9);
        }
        Ok(())
    }

    #[test]
    fn cached_counts_and_missing_usage() {
        assert_eq!(
            usage(
                &json!({"usage":{"input_tokens":7,"cache_read_input_tokens":5,
            "cache_creation_input_tokens":11,"output_tokens":2}})
            ),
            Some((23, 2))
        );
        assert_eq!(usage(&json!({"usage":{"input_tokens":10}})), None);
        assert_eq!(
            usage(
                &json!({"usage":{"input_tokens":12,"input_tokens_details":{"cached_tokens":2},"output_tokens":5}})
            ),
            Some((12, 5))
        );
    }

    #[test]
    fn comparison_rejects_changed_scores_and_incomplete_runs() -> Result<()> {
        let original: Value = serde_json::from_str(include_str!("../docs/benchmarks/rules.json"))?;
        verify(original.clone())?;
        let mut edited = original.clone();
        edited["correct"] = json!(0);
        assert!(verify(edited).is_err());
        let mut edited = original.clone();
        edited["results"][0]["cited_ids"] = json!(["e1"]);
        assert!(verify(edited).is_err());
        let mut edited = original;
        edited["rounds"] = json!(4);
        assert!(verify(edited).is_err());
        Ok(())
    }
}
