#!/usr/bin/env bash
# Optional Linux x86_64 launcher with verified local tools.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -sm)" == "Linux x86_64" ]] || { echo "This launcher needs Linux x86_64." >&2; exit 1; }
[[ $# == 0 || ( $# == 1 && $1 == --rootless ) ]] || { echo "Usage: lab/linux.sh [--rootless]" >&2; exit 1; }
umask 077
base="${XDG_CACHE_HOME:-$HOME/.cache}/incidentpilot/lab-v1"
mkdir -p "$base"/{bin,run,client}
exec 9>"$base/run.lock"
flock -n 9 || { echo "Another lab is using this cache." >&2; exit 1; }
export PATH="$base/bin:$PATH"
fetch() {
  local path="$base/$1" sha="$2" url="$3"
  if [[ ! -f "$path" ]] || ! echo "$sha  $path" | sha256sum --check --status; then
    curl --proto '=https' --proto-redir '=https' -fsSL --retry 2 "$url" -o "$path.part"
    echo "$sha  $path.part" | sha256sum --check --status
    mv "$path.part" "$path"
  fi
}
fetch bin/kind aee6151561422756b764a4ae28e7f44cda5af5a9eead3cc9985112b1de8d8e0d \
  https://github.com/kubernetes-sigs/kind/releases/download/v0.33.0/kind-linux-amd64
fetch bin/kubectl 6129359f4e1f3848a5572ccb0b26cf28b8ca08cef38c95a765b2f64a2c961a2f \
  https://dl.k8s.io/release/v1.37.0/bin/linux/amd64/kubectl
fetch prometheus.tgz 9a73a05033c76ccec9dba2285eabdd897d347186908fa79417356f915fdb9427 \
  https://github.com/prometheus/prometheus/releases/download/v3.17.0/prometheus-3.17.0.linux-amd64.tar.gz
tar -xzf "$base/prometheus.tgz" -C "$base/bin" --strip-components=1 prometheus-3.17.0.linux-amd64/prometheus
chmod +x "$base/bin/"{kind,kubectl,prometheus}
if [[ ${1:-} == --rootless ]]; then
  for cmd in dockerd docker systemd-run newuidmap newgidmap; do command -v "$cmd" >/dev/null; done
  fetch bin/slirp4netns ceb1be636223078d3f7bac59ac65dc316b4d8b04291ba2781553c52b8199309a \
    https://github.com/rootless-containers/slirp4netns/releases/download/v1.3.8/slirp4netns-x86_64
  fetch rootless.tgz 6d5c1ca19b94d47a7fe07af0156fb1a228728880d2a45baaa013afa39bf2d200 \
    https://download.docker.com/linux/static/stable/x86_64/docker-rootless-extras-29.10.2.tgz
  tar -xzf "$base/rootless.tgz" --strip-components=1 -C "$base/bin"
  chmod +x "$base/bin/slirp4netns"
  unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH
  export DOCKER_HOST="unix://$base/run/docker.sock" DOCKER_CONFIG="$base/client"
  unit="incidentpilot-lab-$$"
  systemd-run --user -u "$unit" --collect -p Delegate=yes --setenv="PATH=$PATH" \
    --setenv="DOCKER_CONFIG=$DOCKER_CONFIG" --setenv="DOCKERD_ROOTLESS_ROOTLESSKIT_STATE_DIR=$base/run/kit" \
    "$base/bin/dockerd-rootless.sh" --host="$DOCKER_HOST" --data-root="$base/data" \
    --exec-root="$base/run/engine" --pidfile="$base/run/engine.pid" --log-level=warn
  trap 'systemctl --user stop "$unit"' EXIT
  for _ in {1..30}; do
    if docker info >/dev/null 2>&1; then break; fi
    sleep 1
  done
fi
./lab/run.sh
