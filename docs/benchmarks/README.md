# Can a restart explain an earlier checkout failure?

A checkout service reports 100% errors. Its pod starts crash-looping one second **after** the first breach. The restart is real in this modified timeline. Can it explain the earlier errors?

In three runs, both local models picked the rollout every time. It cited existing events, including the late restart. A check that only looked for valid event IDs would have passed those answers.

## Study design

The [Kubernetes lab](../../lab/README.md) supplied four distinct timelines. The two experiments had identical healthy baselines and identical recovered snapshots, so the suite uses each once. Four more cases deliberately change one observation at a time. These are small, related examples for testing rule application.

| Case | Intervention | Expected decision |
| --- | --- | --- |
| pool | [Captured timeout](../../lab/evidence/pool/incident.json) | Pool saturation |
| crash | [Captured restart](../../lab/evidence/crash/incident.json) | Rollout crash |
| healthy | [Baseline](../../lab/evidence/pool/baseline.json) | Abstain |
| recovered | [After rollback](../../lab/evidence/crash/recovered.json) | Abstain |
| missing_timeout | Remove the timeout while retaining full utilization | Abstain |
| late_restart | Move the restart to one second after the breach | Abstain |
| pool_with_late_restart | Add a restart one second after the pool incident | Pool saturation |
| crash_with_timeout | Add a timeout while the pool is empty | Rollout crash |

The model gets the classification rules and a timeline with relative seconds, normalized signals and opaque event IDs. It never sees the service name, case name, expected decision, or the rule engine’s findings. The [Rust harness](../../src/benchmark.rs) builds each case and scores it against a fixed key.

- **Correct** counts decisions matching the expected class, including abstentions.
- **Exact** also requires all and only the expected evidence IDs, ignoring order. Duplicates lose credit. An abstention needs an empty list.
- **Exact on positives** excludes the four abstention cases in each round.
- **Invalid responses** include malformed JSON, unsupported decisions and unknown event IDs. They score zero and cause a nonzero exit after reporting. Transport errors stop the run.

## Results

| Run | Correct decisions | Exact on positive cases | Median | p95 | Input / output tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Offline rules | 24/24 | 12/12 | 0.46 µs | 1.04 µs | — |
| Qwen3.8 27B Q4_K_M | 15/24 | 9/12 | 4.54 s | 4.57 s | 6,987 / 717 |
| Qwen3.8 27B Q5_K_M | 15/24 | 9/12 | 5.46 s | 5.91 s | 6,987 / 717 |

Both quantizations made identical decisions and cited identical sets of event IDs. Each got all four captured cases right in each round, but only one of the four modified cases. Every correct decision also had exact citations. Q4 had the lower observed median. The runs used no paid API and did not measure local energy cost.

The [offline rules](rules.json) implement the rubric itself. Their score is a regression check. The [Q4](Q4.json) and [Q5](Q5.json) runs each repeated the same eight timelines three times, in the same order. The 24 decisions per model represent eight unique inputs. These results do not estimate general incident diagnosis accuracy.

## What the validator catches

For each quantization, removing the timeout produced three unsupported pool diagnoses. A restart after the breach produced three unsupported rollout diagnoses. Adding a late restart to the pool incident produced another three unsupported rollout diagnoses.

The [regression test](../../src/benchmark.rs) replays the 18 wrong decisions from both runs through the ordinary review validator. All 18 fail because the suggested hypothesis is absent from the rule engine’s candidate list. On a normal investigation the CLI skips the model entirely when there are no findings. When there are findings, it accepts a supported choice with its ordered evidence list or an abstention. This boundary cannot identify mistakes in the rules themselves.

## Reproduce the comparison

Run from the repository root. The comparison reads saved results offline, checks the case order and answer key, and recomputes scores, usage and timing summaries. It cannot authenticate the source of saved model responses.

```sh
cargo build --release --locked
mkdir -p local
target/release/incidentpilot bench --rounds 3 > local/baseline.json
target/release/incidentpilot compare local/baseline.json docs/benchmarks/Q4.json docs/benchmarks/Q5.json
```

For the measured runs I used llama.cpp build 12973, one local RTX 5080, 35 GPU layers, one slot, a 4096-token context and reasoning disabled. Each quantization ran on a fresh server, Q4 first. Local generation used temperature zero and a 192-token cap. For each model, set `GGUF` to your local file and `MODEL` to a public alias. Start the server in a separate terminal.

```sh
llama-server --offline --host 127.0.0.1 --port 18793 --no-webui --reasoning off \
  -m "$GGUF" -ngl 35 -c 4096 -np 1 -a "$MODEL"
```

```sh
target/release/incidentpilot bench --provider local --port 18793 \
  --model "$MODEL" --rounds 3 > local/model.json
```

The client measures each sequential decision with a monotonic clock. Model timings include serialization, client setup, the HTTP request, inference and response decoding. Server startup and model loading are excluded. Prompt caching is enabled. Rules timings measure in-process investigation on parsed inputs. Percentiles use nearest rank and include the first request. A small sample and host activity can affect timing.

## Optional hosted runs

No hosted API was used in this study. Use [the provider setup guide](../integrations.md#hosted-review) for key variables. Each command below sends **eight potentially billable requests**. Set `--rounds` from 1 to 10 to repeat the suite. The CLI only submits the bundled cases.

```sh
target/release/incidentpilot bench --provider openai --model "$OPENAI_MODEL" \
  --allow-remote > local/openai.json
target/release/incidentpilot bench --provider anthropic --model "$ANTHROPIC_MODEL" \
  --allow-remote > local/anthropic.json
target/release/incidentpilot compare local/openai.json local/anthropic.json
```

For an estimate, add both `--input-rate` and `--output-rate` in USD per million tokens. Missing rates or missing usage produce a null estimate. The calculation uses flat input and output rates, counting cached tokens at the input rate. Discounts, cache-specific rates, electricity and hardware costs are excluded. The report contains the model alias and per-case decisions, so review it before sharing.
