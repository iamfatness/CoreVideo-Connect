#!/usr/bin/env bash
# The LAN lab (plan Task 12 step 4, decision 18), macOS only: Connect on this Mac for an iPhone on
# the same LAN, with TLS (no unencrypted mode), for the latency probe.
#
#   wrangler dev (Worker)   127.0.0.1:8787   ALLOW_TEST_KEY=1, STATIC_NODE_URL=https://<host>:8443,
#                                            PUBLIC_ORIGIN=https://<host>:8444
#   dev harness             127.0.0.1:8788   seeds the show (ConnectAdmin RPC)
#   devnode                 127.0.0.1:8080   control; media on UDP 0.0.0.0:3479, CONNECT_PUBLIC_IP=<LAN IP>
#   Caddy (tls internal)    :8444 -> 8787, :8443 -> 8080, on <host> = $(scutil --get LocalHostName).local
#
# Seeds a two-channel show with two one-use guest links (iPhone: talk 1, listen 2; Reference: talk
# 2, listen 1), prints them and the path of Caddy's root certificate, then runs until Ctrl-C.
# Logs, state and links.json are in target/lan-lab/. See README.md beside this script.
#
# Usage: tools/lan-lab/lan-lab.sh [--ip <LAN IPv4>] [--host <name.local>]
#   --ip    the address the iPhone reaches this Mac on (default: the wired interface's IPv4)
#   --host  the TLS host name (default: <LocalHostName>.local)

set -euo pipefail

usage() {
  sed -n '2,/^$/s/^# \{0,1\}//p' "$0"
}

die() {
  echo "lan-lab: $*" >&2
  exit 1
}

IP=""
HOST=""
while [ $# -gt 0 ]; do
  case "$1" in
    --ip)
      [ $# -ge 2 ] || die "--ip needs an address"
      IP="$2"
      shift 2
      ;;
    --host)
      [ $# -ge 2 ] || die "--host needs a name"
      HOST="$2"
      shift 2
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      usage >&2
      exit 2
      ;;
  esac
done

[ "$(uname -s)" = Darwin ] || die "macOS only"
for tool in caddy node npm cargo curl openssl; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool not found (see tools/lan-lab/README.md)"
done
node_major=$(node -p 'process.versions.node.split(".")[0]')
[ "$node_major" -ge 22 ] || die "node 22.6 or later needed (type stripping for seed.ts)"

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
LAB="$ROOT/tools/lan-lab"
SCRATCH="$ROOT/target/lan-lab"
WORKER_PORT=8787
HARNESS_PORT=8788
NODE_HTTP=8080
NODE_UDP=3479
NODE_TLS=8443
WORKER_TLS=8444
# The node secrets are random per run and never written to the repo: the Worker is reachable from
# the LAN through Caddy, and while STATIC_NODE_URL is set NODE_SECRET reads any show. The Worker
# signs join tokens with the committed test key (ALLOW_TEST_KEY): the lab is for a trusted LAN.
NODE_SECRET=$(openssl rand -hex 32)
NODE_SECRET_KEY=$(openssl rand -hex 32)

# The IPv4 of the first wired interface (Ethernet, USB or Thunderbolt Ethernet; never Wi-Fi,
# Bluetooth or a Thunderbolt bridge) that has one.
wired_ip() {
  local dev addr
  for dev in $(networksetup -listallhardwareports | awk '
      /^Hardware Port:/ { port = $0 }
      /^Device:/ {
        if (port ~ /Ethernet|LAN/ && port !~ /Wi-Fi|Bluetooth|Bridge/) print $2
      }'); do
    addr=$(ipconfig getifaddr "$dev" 2>/dev/null || true)
    if [ -n "$addr" ]; then
      echo "$addr"
      return 0
    fi
  done
  return 1
}

if [ -z "$HOST" ]; then
  HOST="$(scutil --get LocalHostName).local"
fi
if [ -z "$IP" ]; then
  IP=$(wired_ip) || die "no wired interface with an IPv4 address: connect Ethernet or pass --ip"
fi

for port in $WORKER_PORT $HARNESS_PORT $NODE_HTTP $NODE_TLS $WORKER_TLS; do
  if lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
    die "TCP port $port is in use"
  fi
done
if lsof -nP -iUDP:"$NODE_UDP" >/dev/null 2>&1; then
  die "UDP port $NODE_UDP is in use"
fi

rm -rf "$SCRATCH"
mkdir -p "$SCRATCH"
echo "lan-lab: host $HOST, LAN IP $IP; logs in $SCRATCH"

# A process and everything under it (npx -> wrangler -> workerd), children first.
kill_tree() {
  local child
  for child in $(pgrep -P "$1" 2>/dev/null || true); do
    kill_tree "$child"
  done
  kill -TERM "$1" 2>/dev/null || true
}

PIDS=()
cleanup() {
  local pid
  trap - EXIT INT TERM
  # (bash 3.2, as macOS ships it: an empty array is unbound under set -u.)
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do
    kill_tree "$pid"
  done
  wait 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Starts "$@" in the background with its output in $SCRATCH/<name>.log.
start() {
  local name=$1
  shift
  "$@" >"$SCRATCH/$name.log" 2>&1 &
  PIDS+=("$!")
}

# Waits until the URL answers (any status with "any"), or fails after $3 seconds.
wait_for() {
  local url=$1 what=$2 secs=$3 any=${4:-}
  local end=$((SECONDS + secs)) code
  while [ "$SECONDS" -lt "$end" ]; do
    code=$(curl -s -o /dev/null -w '%{http_code}' --max-time 2 "$url" || true)
    if [ -n "$code" ] && [ "$code" != 000 ]; then
      if [ -n "$any" ] || [ "${code:0:1}" = 2 ]; then
        return 0
      fi
    fi
    sleep 0.5
  done
  die "$what not up at $url within $secs s (see $SCRATCH)"
}

cd "$ROOT"
[ -d node_modules ] || npm ci
[ -f web/dist/index.html ] || npm run build -w web
echo "lan-lab: building devnode and connect-probe (release)"
cargo build --release --locked -p connect-server --example devnode -p connect-core --bin connect-probe

ENV_FILE="$SCRATCH/worker.env"
SIGNING_JWK=$(tr -d ' \n\r\t' <"$ROOT/tests/fixtures/connect-test-key.jwk.json")
# The run's secrets: readable by this user only.
: >"$ENV_FILE"
chmod 600 "$ENV_FILE"
cat >"$ENV_FILE" <<EOF
ALLOW_TEST_KEY=1
CONNECT_SIGNING_JWK=$SIGNING_JWK
NODE_SECRET=$NODE_SECRET
STATIC_NODE_URL=https://$HOST:$NODE_TLS
PUBLIC_ORIGIN=https://$HOST:$WORKER_TLS
NODE_SECRET_KEY=$NODE_SECRET_KEY
AWS_ACCESS_KEY_ID=AKIDLANLABNOTAREALKEY
AWS_SECRET_ACCESS_KEY=lan-lab-aws-secret-not-a-secret-0123456789
CF_DNS_TOKEN=lan-lab-dns-token-not-a-secret-0123456789
TALLY_DEV_URL=http://127.0.0.1:$HARNESS_PORT/tally
PLATFORM_DEV_URL=http://127.0.0.1:$HARNESS_PORT
EOF

export WRANGLER_SEND_METRICS=false NO_COLOR=1 CI=1
# A dev registry private to the lab, so the harness binds this Worker and nothing else.
export WRANGLER_REGISTRY_PATH="$SCRATCH/wrangler-registry"
PERSIST="$SCRATCH/wrangler-state"

(cd services/connect && npx wrangler d1 migrations apply corevideo-connect --local \
  --persist-to "$PERSIST" --env-file "$ENV_FILE") >"$SCRATCH/migrations.log" 2>&1 ||
  die "D1 migrations failed (see $SCRATCH/migrations.log)"

start worker bash -c "cd services/connect && exec npx wrangler dev --ip 127.0.0.1 --port $WORKER_PORT \
  --local-upstream $HOST:$WORKER_TLS --persist-to '$PERSIST' --env-file '$ENV_FILE' \
  --show-interactive-dev-session=false --log-level warn"
wait_for "http://127.0.0.1:$WORKER_PORT/.well-known/jwks.json" "wrangler dev" 120

start node env RUST_LOG=info,str0m=warn \
  CONNECT_HTTP_ADDR="127.0.0.1:$NODE_HTTP" \
  CONNECT_UDP_ADDR="0.0.0.0:$NODE_UDP" \
  CONNECT_PUBLIC_IP="$IP" \
  CONNECT_WORKER_URL="http://127.0.0.1:$WORKER_PORT" \
  CONNECT_JWKS_URL="http://127.0.0.1:$WORKER_PORT/.well-known/jwks.json" \
  CONNECT_NODE_SECRET="$NODE_SECRET" \
  "$ROOT/target/release/examples/devnode"
wait_for "http://127.0.0.1:$NODE_HTTP/healthz" "devnode" 60

start harness npx wrangler dev -c tests/dev-harness/wrangler.jsonc --ip 127.0.0.1 \
  --port "$HARNESS_PORT" --inspector-port 9330 --show-interactive-dev-session=false --log-level warn
wait_for "http://127.0.0.1:$HARNESS_PORT/" "dev harness" 120 any

sed "s/@HOST@/$HOST/g" "$LAB/Caddyfile.tmpl" >"$SCRATCH/Caddyfile"
caddy validate --config "$SCRATCH/Caddyfile" --adapter caddyfile >"$SCRATCH/caddy-validate.log" 2>&1 ||
  die "Caddyfile invalid (see $SCRATCH/caddy-validate.log)"
start caddy caddy run --config "$SCRATCH/Caddyfile" --adapter caddyfile
# Through Caddy on loopback (the certificate is checked once the root is trusted; -k until then).
wait_for_tls() {
  local end=$((SECONDS + 60))
  while [ "$SECONDS" -lt "$end" ]; do
    if curl -sk -o /dev/null --max-time 2 --resolve "$HOST:$WORKER_TLS:127.0.0.1" \
      "https://$HOST:$WORKER_TLS/.well-known/jwks.json"; then
      return 0
    fi
    sleep 0.5
  done
  die "Caddy not serving https://$HOST:$WORKER_TLS within 60 s (see $SCRATCH/caddy.log)"
}
wait_for_tls

node --experimental-strip-types "$LAB/seed.ts" --harness "http://127.0.0.1:$HARNESS_PORT" \
  --origin "https://$HOST:$WORKER_TLS" --out "$SCRATCH/links.json.tmp" ||
  die "seeding failed"

CA_DIR=$(caddy environ 2>/dev/null | sed -n 's/^caddy\.AppDataDir=//p')
ROOT_CRT="$CA_DIR/pki/authorities/local/root.crt"
[ -f "$ROOT_CRT" ] || die "Caddy's root certificate not found at $ROOT_CRT"
cp "$ROOT_CRT" "$SCRATCH/caddy-root.crt"
REF=$(node -p 'JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")).reference' "$SCRATCH/links.json.tmp")
mv "$SCRATCH/links.json.tmp" "$SCRATCH/links.json"

cat <<EOF

Caddy root certificate: $ROOT_CRT
  (copy: $SCRATCH/caddy-root.crt; AirDrop it to the iPhone, see README.md)

Reference (this Mac):
  target/release/connect-probe run --link '$REF' --name Reference --talk 2 --seconds 300 --out ref.json
Pair:
  target/release/connect-probe pair iphone.json ref.json
  target/release/connect-probe pair ref.json iphone.json

Running; Ctrl-C stops everything.
EOF

wait
