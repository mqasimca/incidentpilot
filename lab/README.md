# Checkout incident lab

A checkout request returns HTTP 503 after a rollout. Did the change exhaust the connection pool or did a dependency crash? Both experiments change the same Deployment and produce the same HTTP symptom. The evidence that separates them comes from different systems.

## What the lab captured

In a verified run, the error reading went from 0% to 100% and back to 0% in both cases. The requests are controlled probes against a single pod. A percentage here describes the probes in the window, not the error rate of a real customer workload.

| Observation | [Pool report](evidence/pool/report.png) | [Crash report](evidence/crash/report.png) |
| --- | --- | --- |
| At the first breach | 100% pool usage and a checkout timeout | 0% pool usage and no timeout |
| Kubernetes | New ReplicaSet, no restart backoff | New ReplicaSet followed by restart backoff |
| First thing to check | Which operation is holding the connection? | Which container failed to start and why? |
| After rollback | [Healthy final sample](evidence/pool/recovered.json) | [Healthy final sample](evidence/crash/recovered.json) |

![The crash report highlights a Kubernetes restart two seconds before the first HTTP error sample](evidence/crash/report.png)

## Run locally

On x86-64 Linux with stable Rust, Docker Engine, Bash, curl, tar, gzip, jq, flock and sha256sum, run one of the following from the repository root.

```sh
# Use a running local Docker daemon
./lab/linux.sh

# Or start a dedicated rootless daemon for the run
./lab/linux.sh --rootless
```

The second option needs a systemd user session, cgroup v2 delegation, unprivileged user namespaces, newuidmap, newgidmap and subordinate UID/GID ranges. See [kind rootless setup](https://kind.sigs.k8s.io/docs/user/rootless/). Docker Engine still needs to be installed. The launcher verifies pinned downloads and caches tools and rootless image layers under `$XDG_CACHE_HOME/incidentpilot/lab-v1` or `~/.cache/incidentpilot/lab-v1`. Allow several GB of free disk space.

Already have kind, kubectl and Prometheus on PATH? Run `./lab/run.sh` with a running local Docker daemon. The tested versions were kind 0.33.0, Kubernetes and kubectl 1.37.0, Prometheus 3.17.0 and Docker 29.10.2.

## Isolation

The runner creates a randomly named single-node kind cluster, a private temporary kubeconfig and two namespaces. All port forwards, the Kubernetes API proxy and Prometheus listen on loopback. Use a trusted development machine because local processes can reach the temporary proxy with cluster admin access. The image contains a single statically linked Rust binary. Both containers run as an unprivileged user with no service account token.

Only the lab script changes the disposable Deployment. IncidentPilot collects telemetry and writes reports without making changes or calling a model. The runner stops its processes, deletes the cluster and removes its demo image on exit. Hard kills can bypass cleanup. Check `kind get clusters` on the same Docker daemon and remove only the exact cluster named in that run's output.

## What happens

1. A Rust checkout service queries an in-memory price store over TCP. A successful HTTP request returns the price 499. Prometheus scrapes once per second. The runner waits for a healthy baseline spanning two 15-second query samples.
2. A Deployment update replaces the pod. In the pool experiment the only store connection stays checked out. Requests wait 50 ms for a slot, then return 503. In the crash experiment the store exits on startup. The runner waits for a Kubernetes BackOff event before probing the failed dependency.
3. IncidentPilot reads Prometheus and the Kubernetes API through local ports. The runner checks the HTTP response body, measured error percentage, expected hypothesis and evidence links.
4. The runner undoes the rollout and checks three successful requests and zero error readings. A ten-minute snapshot may still include the earlier failure, so recovery uses the latest sample.
5. The second case uses a separate namespace and Prometheus data directory to avoid mixing failures.

The store is deliberately small. This demonstrates connection contention and Kubernetes restart behavior under controlled probes. It does not benchmark a production database or estimate time to detection. Prometheus reads the last ten seconds of requests per process, and an idle process omits the error metric.

## Inspect and replay

Each run prints its ignored output directory under `local/`. Both `pool/` and `crash/` contain baseline, incident and recovered snapshots plus JSON and standalone HTML reports. Click an evidence ID in the HTML report to highlight its source.

For a quick offline replay, these normalized snapshots came from a local lab run. They contain relative timings and generated event IDs. Exact timings and IDs can differ on subsequent runs.

| Fault | Incident evidence | Expected finding |
| --- | --- | --- |
| [Pool held](evidence/pool/incident.json) | Full pool, checkout timeout and HTTP errors | `pool_saturation` |
| [Store crash](evidence/crash/incident.json) | ReplicaSet creation, container restart backoff and HTTP errors | `rollout_crash` |

```sh
cargo run --locked -- lab/evidence/crash/incident.json
cargo run --locked -- lab/evidence/pool/incident.json --format html > report.html
cargo test --locked --test lab
```
