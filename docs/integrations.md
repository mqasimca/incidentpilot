# Collect, investigate and review

## Live telemetry

Use an existing local Prometheus server or a port forward. The optional Kubernetes adapter expects a local kubectl proxy. This example assumes a service and Deployment called `checkout` in namespace `shop`.

```sh
cargo build --locked
mkdir -p local
# In a separate terminal, for optional Kubernetes events
# kubectl proxy --address=127.0.0.1 --port=8001
target/debug/incidentpilot collect --service checkout --namespace shop \
  --prometheus-port 9090 --kube-port 8001 > local/checkout.json
target/debug/incidentpilot local/checkout.json --format html > local/report.html
```

Omit `--kube-port` for Prometheus alone. The proxy uses your Kubernetes credentials. Use a trusted read-only context, keep the proxy on loopback and stop it when done. Keep real snapshots and reports in the ignored `local/` directory.

### Prometheus

Each [range query](https://prometheus.io/docs/prometheus/latest/querying/api/#range-queries) covers 600 seconds ending at the current Unix second or `--end UNIX_SECONDS`, with a 15-second step. Configure recording rules to expose one series per namespace and service. Each selector includes both labels.

| Metric | Meaning | Required |
| --- | --- | --- |
| `incidentpilot_http_5xx_percent` | Percentage of HTTP responses with 5xx status, from 0 to 100 | Yes |
| `incidentpilot_pool_used_percent` | Connections in use as a percentage of capacity | No |
| `incidentpilot_pool_timeouts` | Connection checkout timeouts during the last interval | No |

Use an interval count for timeouts. A cumulative counter would make every later sample look like a timeout. For example, given a counter named `db_pool_timeouts_total`, use a rule such as `sum by (namespace, service) (increase(db_pool_timeouts_total[1m]))` and account for the one-minute window when interpreting evidence.

An absent optional series prevents a pool finding. Duplicate series, non-finite samples, warning responses and missing HTTP data cause collection to fail. Metric IDs include seconds before the window end. Sample timestamps are observation times, so the true incident onset can fall between samples.

### Kubernetes

The collector uses GET requests for one Deployment and lists ReplicaSets, pods and core/v1 events. Label ReplicaSets and pods with `app.kubernetes.io/name=checkout`. IncidentPilot follows controller UIDs from the Deployment through ReplicaSets to current pods. It considers only matching BackOff events about restarting failed containers. It reads the event series' last observation, falling back to the last timestamp or event time.

ReplicaSet creation is a rollout signal. A rollback that reuses an existing ReplicaSet may be missed. A restart can belong to an older revision. Deleted pods, missing labels and expired events can leave gaps. Kubernetes queries always use current objects, even with a historical Prometheus end time. Save the snapshot for replay. Raw pod specs, annotations, messages and UIDs are excluded from the snapshot.

## Hosted review

Set the corresponding API key and model name in your shell environment. These examples make potentially billable requests using synthetic data.

```sh
target/debug/incidentpilot fixtures/competing.json --format json \
  --provider openai --model "$OPENAI_MODEL" --allow-remote
target/debug/incidentpilot fixtures/competing.json --format json \
  --provider anthropic --model "$ANTHROPIC_MODEL" --allow-remote
```

| Provider | Key variable | API |
| --- | --- | --- |
| OpenAI | `OPENAI_API_KEY` | [Responses](https://developers.openai.com/api/docs/guides/text) with `store: false` |
| Anthropic | `ANTHROPIC_API_KEY` | [Messages](https://platform.claude.com/docs/en/api/messages/create) |

Hosted requests include signal types, relative times, numeric values, candidate keys and synthetic event aliases. The service name, original event IDs and raw collector responses stay local. Signal patterns can still be sensitive. Check your data policy before sending operational data. Redirects and system proxies are disabled.

IncidentPilot maps aliases back to local IDs and accepts only an exact citation list for one existing hypothesis or an empty abstention. Provider errors or malformed output stop the command. Run without model flags to see the deterministic results.

## MCP

Build with `cargo build --release --locked`. Configure your client to launch the binary over stdio. Replace the example path.

```json
{
  "mcpServers": {
    "incidentpilot": {
      "command": "/absolute/path/to/incidentpilot/target/release/incidentpilot",
      "args": ["mcp"]
    }
  }
}
```

The [MCP tool](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) is named `investigate`. Its arguments are the snapshot object itself, such as [the pool fixture](../fixtures/pool.json). It returns a structured report and a JSON text copy. It cannot open paths, trigger collection, contact a model or run commands. Each newline-delimited JSON-RPC message is capped at 2 MiB. The client receives the service and event IDs you submit.

## Evaluation

Run `target/debug/incidentpilot eval`. The executable includes four versioned fixtures. Each case compares the full set of candidate keys and their ordered evidence IDs with a fixed answer key. Any missing or extra hypothesis fails the run with a nonzero exit status. JSON includes expected and actual results and elapsed microseconds for parsing and investigation. Timings vary. This offline evaluation measures rule behavior only. It does not estimate model quality, provider latency or cost.
