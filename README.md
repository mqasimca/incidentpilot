# IncidentPilot

Investigate a service incident from a local JSON snapshot. This Rust CLI builds a timeline, links each hypothesis to the observations that support it and suggests what to verify next. It has no remediation commands.

**Example** · Checkout errors rise to 12.4% after a rollout. A pod is restarting, but the database connection pool is also 98% full and a connection request timed out. Which explanation should the on-call engineer check first?

![IncidentPilot shows both hypotheses and highlights the pool usage event cited by the first finding](docs/report.png)

[Collect live telemetry](docs/integrations.md#live-telemetry) · [Review with OpenAI or Anthropic](docs/integrations.md#hosted-review) · [Connect MCP](docs/integrations.md#mcp) · [Evaluate the rules](docs/integrations.md#evaluation)

## Try the incident

Use current stable Rust. The first build downloads dependencies. The default investigation needs no network, credentials or model.

```sh
cargo run --locked -- fixtures/competing.json
cargo run --locked -- eval
cargo run --locked -- fixtures/competing.json --format html > report.html
cargo run --locked -- fixtures/competing.json --format json > target/report.json
```

Open `report.html` locally. Click an evidence ID to highlight its row in the timeline. Collapse a finding’s next check to focus on the other one.

## Reproduce two Kubernetes incidents

The [checkout lab](lab/README.md) runs a Rust service in a disposable kind cluster. Two rollouts produce HTTP 503s. One holds the only connection to a price store. The other crashes the store. The runner checks Prometheus and Kubernetes evidence for each diagnosis, rolls back and verifies recovery.

```sh
# Replay a captured incident without Docker
cargo run --locked -- lab/evidence/crash/incident.json

# Run both faults on Linux x86-64 with local Docker
./lab/linux.sh
```

## Can a model cite real events and still get the cause wrong?

In a [blind replay study](docs/benchmarks/README.md), a local model blamed a restart that happened **one second after** the first HTTP error spike. It made the same mistake in all three rounds. The event existed, but its timing ruled it out.

Replay the eight-case rules baseline or check the saved comparisons without a model or API key.

```sh
cargo run --locked -- bench
cargo run --locked -- compare docs/benchmarks/*.json
```

## How the investigation works

1. Validate the snapshot and isolate the selected service. Sort events by relative time and ID.
2. Find its first HTTP 5xx sample at or above 5%. Examine the preceding 300 seconds, including both endpoints.
3. Flag pool saturation if the latest pool sample is at least 90% and a checkout timed out in the window. Flag a rollout if a crash loop followed the most recent deployment in the window.
4. Keep every supported hypothesis. Without a breach or supporting events, return `insufficient_evidence`.

Time correlation cannot establish a root cause. A crash could affect an older pod, and a slow query could explain pool exhaustion. Check revision identity, connection wait time and query latency before acting.

## Snapshot contract

See [the competing incident](fixtures/competing.json). A snapshot contains a `service` and 1–10,000 `events` in up to 2 MiB. Each event has a unique `id`, a `service`, integer `seconds` relative to one shared reference time and a `signal`. IDs and service names allow 1–64 ASCII letters, digits, dots, underscores and hyphens.

| Source | Normalized signal |
| --- | --- |
| HTTP errors | `{"http5xx_percent":12.4}` |
| Database pool gauge | `{"pool_used_percent":98}` |
| Application log | `"pool_timeout"` |
| Deployment history | `"deployment"` |
| Kubernetes pod state | `"crash_loop"` |

These are normalized inputs. The optional `collect` command converts Prometheus range queries and Kubernetes observations to this same format. JSON output uses `schema_version: 1`, with findings under `hypotheses` and evidence IDs referencing `timeline`.

## Optional local model review

With a trusted local chat server running, substitute its model alias and port.

```sh
cargo run --locked -- fixtures/competing.json --model reviewer --port 8080 --format json
```

With the default local provider, the CLI sends the scoped report to `http://127.0.0.1:8080/v1/chat/completions` only when you pass a model and findings exist. Proxies and redirects are disabled. Check how your server logs or forwards requests before using sensitive data.

The model may select a finding by key and copy its exact evidence list, or abstain. Invalid responses fail the command. Omit `--model` to run the deterministic analysis alone. A valid citation list proves that the references exist, not that the selected cause is correct.

## Reproduce the checks

| Synthetic fixture | Expected hypotheses | Expected evidence |
| --- | --- | --- |
| [Pool](fixtures/pool.json) | Pool saturation | m2, l1, m3 |
| [Rollout](fixtures/rollout.json) | Rollout crash | d1, k1, m3 |
| [Competing](fixtures/competing.json) | Both | Both lists above |
| [Inconclusive](fixtures/inconclusive.json) | None | Crash occurs after the first breach |

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The [tests](tests/triage.rs) check exact evidence, input order, service isolation, time boundaries and model output validation. They run without a model. In one separate local llama.cpp smoke test, the model selected the matching finding for each single-hypothesis fixture and prioritized the rollout in the competing case. The inconclusive fixture skipped review. These four examples do not measure production accuracy.
