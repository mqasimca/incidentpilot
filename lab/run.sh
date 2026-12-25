#!/usr/bin/env bash
# Create an isolated disposable cluster. Never use the caller's kubeconfig.
set -euo pipefail
cd "$(dirname "$0")/.."
for tool in kind kubectl docker prometheus cargo rustc curl jq tar; do
  command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }
done
[[ $(uname -s) == Linux ]] || { echo "The static demo build requires Linux" >&2; exit 1; }
host=${DOCKER_HOST:-$(docker context inspect --format '{{.Endpoints.docker.Host}}')}
[[ $host == unix://* ]] || { echo "Use a local Docker socket" >&2; exit 1; }
unset DOCKER_CONTEXT
export DOCKER_HOST="$host" KIND_EXPERIMENTAL_PROVIDER=docker
docker info >/dev/null
cargo build --locked --release
ip="${CARGO_TARGET_DIR:-target}/release/incidentpilot"
umask 077
mkdir -p local
out=$(mktemp -d "$PWD/local/lab-XXXXXXXX")
tmp=$(mktemp -d)
cluster="ip-$(basename "$out" | tr '[:upper:]' '[:lower:]')"
export KUBECONFIG="$tmp/kubeconfig"
image="incidentpilot-shop:$cluster"
pf='' prom='' proxy='' created='' imported=''
stop() {
  if [[ -n "$1" ]]; then kill "$1" 2>/dev/null || true; wait "$1" 2>/dev/null || true; fi
}
cleanup() {
  code=$?
  trap - EXIT
  set +e
  stop "$pf"; stop "$prom"; stop "$proxy"
  if [[ $code != 0 ]]; then
    for log in "$tmp"/*.log; do [[ ! -f "$log" ]] || tail -5 "$log" >&2; done
  fi
  if [[ $created ]]; then kind delete cluster --name "$cluster" || code=1; fi
  if [[ $imported ]]; then docker image rm "$image" >/dev/null || code=1; fi
  if [[ -d "$tmp" ]]; then find "$tmp" -depth -delete; fi
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
echo "Results in $out"
rustc --edition 2024 -D warnings -C target-feature=+crt-static -C strip=symbols -O lab/shop.rs -o "$tmp/shop"
chmod 755 "$tmp/shop"
tar -C "$tmp" -cf - shop | docker import - "$image" >/dev/null
imported=yes
kind create cluster --name "$cluster" --kubeconfig "$KUBECONFIG" --wait 120s \
  --image kindest/node:v1.37.0@sha256:a1ed56cfb0e7b93589bdf97c8cd566405a265939e3620fc4f5de89adff580ae5
created=yes
[[ $(kubectl config current-context) == "kind-$cluster" ]]
kind load docker-image --name "$cluster" "$image"
k() { kubectl --context "kind-$cluster" --request-timeout=10s -n "$ns" "$@"; }
retry() {
  for _ in {1..60}; do if "$@"; then return 0; fi; sleep 1; done
  echo "Timed out waiting for $1" >&2
  return 1
}
port_from() {
  local value
  value=$(grep -oE '127\.0\.0\.1:[1-9][0-9]*' "$1" | head -1) || return 1
  found=${value##*:}
}
kubectl proxy --address=127.0.0.1 --port=0 >"$tmp/proxy.log" 2>&1 &
proxy=$!
retry port_from "$tmp/proxy.log"
api=$found

# Reconnect the same scrape target after replacing the pod.
running() {
  pod=$(k get pods -l app.kubernetes.io/name=checkout -o json | jq -r --arg prev "$previous" '
    .items[] | select(.metadata.deletionTimestamp == null and .metadata.name != $prev)
    | select(any(.status.containerStatuses[]?; .name=="checkout" and .state.running))
    | .metadata.name') || return 1
  [[ -n "$pod" && "$pod" != *$'\n'* ]]
}
connect_pod() {
  retry running
  : >"$tmp/forward.log"
  kubectl -n "$ns" port-forward --address 127.0.0.1 "pod/$pod" "$http:8080" >"$tmp/forward.log" 2>&1 &
  pf=$!
  retry port_from "$tmp/forward.log"
  http=$found
}
request() {
  status=$(curl --noproxy '*' -s --max-time 3 -o "$tmp/body" -w '%{http_code}' "http://127.0.0.1:$http/checkout") || return 1
  [[ "$status" == "$1" && $(cat "$tmp/body") == "$2" ]]
}
backoff() {
  k get events --field-selector "involvedObject.name=$pod,reason=BackOff" -o json |
    jq -e 'any(.items[]; .message | contains("restarting failed container"))' >/dev/null
}
observe() {
  request "$1" "$2" || return 1
  "$ip" collect --service checkout --namespace "$ns" --prometheus-port "$metrics" --kube-port "$api" >"$tmp/sample.json" 2>"$tmp/collect.log" || return 1
  jq -e --argjson v "$3" 'any(.events[]; .seconds==0 and .signal.http5xx_percent? == $v)' "$tmp/sample.json" >/dev/null
}
baseline() {
  observe 200 499 0 || return 1
  jq -e 'any(.events[]; .seconds == -15 and .signal.http5xx_percent? == 0)' "$tmp/sample.json" >/dev/null
}
for fault in pool crash; do
  ns="demo-$fault"
  dir="$out/$fault"
  mkdir "$dir"
  kubectl create namespace "$ns"
  sed "s/LAB_IMAGE/$image/g" lab/shop.yaml | k create -f -
  previous='' http=''
  connect_pod
  retry request 200 499
  cat >"$tmp/prom.yml" <<YAML
global:
  scrape_interval: 1s
  scrape_timeout: 800ms
scrape_configs:
  - job_name: lab
    static_configs:
      - targets: ['127.0.0.1:$http']
        labels:
          service: checkout
          namespace: $ns
YAML
  : >"$tmp/prom.log"
  prometheus --config.file="$tmp/prom.yml" --web.listen-address=127.0.0.1:0 \
    --storage.tsdb.path="$tmp/$fault" >"$tmp/prom.log" 2>&1 &
  prom=$!
  retry port_from "$tmp/prom.log"
  metrics=$found
  retry baseline
  cp "$tmp/sample.json" "$dir/baseline.json"
  echo "$fault · healthy baseline verified"
  stop "$pf"; pf=; previous=$pod
  k set env deployment/checkout "FAULT=$fault"
  connect_pod
  if [[ $fault == crash ]]; then
    retry backoff
    message="price store unavailable"; expected=rollout_crash
  else
    message="pool timeout"; expected=pool_saturation
  fi
  retry observe 503 "$message" 100
  jq -e 'any(.events[]; .seconds < 0 and .signal.http5xx_percent? == 0)' "$tmp/sample.json" >/dev/null
  cp "$tmp/sample.json" "$dir/incident.json"
  "$ip" "$dir/incident.json" --format json >"$dir/report.json"
  "$ip" "$dir/incident.json" --format html >"$dir/report.html"
  jq -e --arg key "$expected" '([.hypotheses[].key] == [$key]) and
    ([.hypotheses[].evidence[]] - [.timeline[].id] == [])' "$dir/report.json" >/dev/null
  echo "$fault · HTTP 503 and $expected verified"
  stop "$pf"; pf=; previous=$pod
  k rollout undo deployment/checkout
  connect_pod
  # Require fresh scrapes from the restored pod, not a cached zero.
  retry request 200 499
  sleep 2
  for _ in {1..3}; do retry observe 200 499 0; sleep 1; done
  cp "$tmp/sample.json" "$dir/recovered.json"
  echo "$fault · rollback and HTTP 200 verified"
  stop "$pf"; pf=; stop "$prom"; prom=
done
