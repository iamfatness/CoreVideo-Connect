#!/bin/bash
# Local test of the node boot path, no cloud: runs infra/node/boot.sh and turn-certs.sh in an
# Amazon Linux 2023 container against a fake IMDSv2 and a fake Worker (fake_cloud.py), then starts
# the pinned coturn image on the rendered config with a self-signed certificate and checks that it
# loads it and reloads it on SIGUSR2, and that it relays with credentials minted as the Worker mints
# them (services/connect/src/turn.ts) and only to the mixer: wrong or expired credentials, the
# metadata service and VPC addresses are refused.
#
#   infra/node/test/boot-test.sh        (needs Docker; from anywhere)
#
# Checks: first boot bootstraps once and writes root-only files; a second boot (stop/start, new
# IPs, the Worker now refusing the spent code) never bootstraps again and picks up the new
# addresses; a first boot with a spent code fails loudly; a damaged node.env fails loudly.

set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
node=$(cd "$here/.." && pwd)
repo=$(cd "$node/../.." && pwd)
# shellcheck source=/dev/null
. "$node/images.env"
# Git Bash on Windows: hand Docker Windows paths, and stop MSYS rewriting container paths.
export MSYS_NO_PATHCONV=1
hostpath() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi; }

echo "== boot.sh in $AL2023_TEST_IMAGE"
docker run --rm -v "$(hostpath "$node"):/node:ro" "$AL2023_TEST_IMAGE" bash -euo pipefail -c '
dnf install -y -q jq python3 findutils diffutils >/dev/null
st=/tmp/fake; mkdir -p $st /etc/corevideo-connect
cp /node/node.conf /etc/corevideo-connect/node.conf
sed -i "s|^CONNECT_WORKER_URL=.*|CONNECT_WORKER_URL=http://127.0.0.1:8787|" /etc/corevideo-connect/node.conf
cp /node/turnserver.conf /etc/corevideo-connect/turnserver.conf.in
echo 203.0.113.10 > $st/public-ip; echo 10.0.1.10 > $st/private-ip; echo 200 > $st/bootstrap-status
python3 /node/test/fake_cloud.py $st & for i in $(seq 50); do [ -e $st/ready ] && break; sleep 0.1; done
export IMDS_URL=http://127.0.0.1:8169
fail() { echo "FAIL: $*"; exit 1; }

/node/boot.sh
[ "$(wc -l < $st/bootstrap-calls)" = 1 ] || fail "one bootstrap call"
s=/var/lib/corevideo-connect; r=/run/corevideo-connect
[ "$(stat -c %a $s)" = 700 ] && [ "$(stat -c %a $s/node.env)" = 600 ] || fail "state modes"
[ "$(stat -c %a $r/server.env)" = 600 ] && [ "$(stat -c %a:%u $r/turnserver.conf)" = 400:65534 ] || fail "run modes"
grep -qx CONNECT_NODE_ID=abcdefghijklmnop $r/server.env || fail "node id"
grep -qx CONNECT_PUBLIC_IP=203.0.113.10 $r/server.env || fail "public ip"
grep -qx CONNECT_JWKS_URL=http://127.0.0.1:8787/.well-known/jwks.json $r/server.env || fail "jwks"
grep -q CONNECT_TURN_SECRET $r/server.env && fail "turn secret leaked into server.env"
grep -qx CONNECT_NODE_HOST=n-abcdefghijklmnop.connect.corevideo.io $r/caddy.env || fail "caddy host"
grep -qx "external-ip=203.0.113.10/10.0.1.10" $r/turnserver.conf || fail "turn external ip"
grep -qx "allowed-peer-ip=203.0.113.10" $r/turnserver.conf || fail "turn peer"
grep -qx "static-auth-secret=TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT_" $r/turnserver.conf || fail "turn secret"
grep -qE "@[A-Z_]+@" $r/turnserver.conf && fail "unfilled placeholder"
grep -qx "user-quota=48" $r/turnserver.conf && grep -qx "total-quota=1200" $r/turnserver.conf || fail "turn quotas"
echo "first boot ok"

# Stop/start: new addresses, the code is spent (the Worker would answer 401), tmpfs /run is empty.
rm -rf $r; echo 198.51.100.20 > $st/public-ip; echo 10.0.1.20 > $st/private-ip; echo 401 > $st/bootstrap-status
/node/boot.sh
[ "$(wc -l < $st/bootstrap-calls)" = 1 ] || fail "second boot must not bootstrap"
grep -qx CONNECT_PUBLIC_IP=198.51.100.20 $r/server.env || fail "new public ip"
grep -qx "allowed-peer-ip=198.51.100.20" $r/turnserver.conf || fail "new turn peer"
echo "second boot ok"

# A spent code on a fresh disk fails at once (401 is not retried).
rm -rf $s $r
if /node/boot.sh 2>/tmp/err; then fail "spent code must fail"; fi
grep -q "bootstrap refused: HTTP 401" /tmp/err || fail "401 message"
[ ! -e $s/node.env ] || fail "no node.env after a refusal"
echo "spent code fails ok"

# A damaged node.env fails.
mkdir -p $s; echo CONNECT_NODE_ID=x > $s/node.env
if /node/boot.sh 2>/tmp/err; then fail "damaged node.env must fail"; fi
grep -q damaged /tmp/err || fail "damaged message"
echo "damaged node.env fails ok"

# turn-certs.sh: no certificate yet -> mark; certificate appears -> copied for coturn.
rm -rf $s $r; echo 200 > $st/bootstrap-status; rm $st/bootstrap-calls; /node/boot.sh 2>/dev/null
export CONNECT_DOCKER=true
/node/turn-certs.sh --wait 0
[ -e $r/turn-started-without-tls ] && fail "no mark without --wait"
/node/turn-certs.sh --wait 1
[ -e $r/turn-started-without-tls ] || fail "mark when coturn starts without TLS"
h=n-abcdefghijklmnop.connect.corevideo.io
d=/var/lib/caddy/caddy/certificates/acme-v02.api.letsencrypt.org-directory/$h
mkdir -p $d; echo CERT > $d/$h.crt; echo KEY > $d/$h.key
/node/turn-certs.sh --wait 5
[ "$(cat $s/turn-tls/cert.pem)" = CERT ] && [ "$(stat -c %a:%u $s/turn-tls/key.pem)" = 400:65534 ] || fail "cert copied"
[ -e $r/turn-started-without-tls ] && fail "mark cleared once coturn starts with TLS"
echo "turn-certs ok"
echo ALL BOOT CHECKS PASSED
'

echo "== coturn $COTURN_IMAGE on the rendered config"
# Scratch under the repo's target/ (gitignored), never a shared /tmp.
work="$repo/target/node-boot-test"
rm -rf "$work"
mkdir -p "$work/tls"
cp "$node/turnserver.conf" "$work/turnserver.conf.in"
trap 'docker rm -f connect-turn-test >/dev/null 2>&1 || true' EXIT
docker run --rm --user 0 -v "$(hostpath "$work/tls"):/out" --entrypoint sh "$COTURN_IMAGE" -c \
	'cd /out && openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -subj /CN=turn.test -keyout key.pem -out cert.pem 2>/dev/null && chmod 444 key.pem cert.pem'
# The container's own address stands in for the node's public and private IPv4 (coturn refuses
# loopback peers whatever the config says), rendered as boot.sh does.
docker run -d --name connect-turn-test -v "$(hostpath "$work"):/w:ro" --entrypoint sh "$COTURN_IMAGE" -c '
ip=$(hostname -i | cut -d" " -f1)
sed -e "s/@PUBLIC_IP@/$ip/g; s/@PRIVATE_IP@/$ip/g; s/@HOST@/turn.test/g; s/@REALM@/connect.test/g" \
    -e "s/@TURN_SECRET@/TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT_/g" -e "s|/etc/coturn/tls/|/w/tls/|"     /w/turnserver.conf.in >/tmp/turnserver.conf
exec turnserver -c /tmp/turnserver.conf' >/dev/null
# REST credentials exactly as services/connect/src/turn.ts mints them. Each check runs once, after
# coturn and the peer are ready: coturn answers a STUN binding request on 3478 and the peer's UDP
# socket is bound (a check sent before coturn listens fails at once with "recv: Connection
# refused", which a fixed sleep after `docker run` let happen on a slow runner).
docker exec connect-turn-test sh -c '
ip=$(hostname -i | cut -d" " -f1)
fail() { echo "FAIL: $*"; exit 1; }
ready() { # ready <what> <seconds> <command...>: polls the command until it succeeds or time runs out.
  what=$1; limit=$2; shift 2; start=$(date +%s)
  until "$@" >/dev/null 2>&1; do
    [ $(( $(date +%s) - start )) -lt "$limit" ] || fail "$what not ready after ${limit} s"
    sleep 0.1
  done
  echo "$what ready after $(( $(date +%s) - start )) s"
}
ready coturn 30 turnutils_stunclient -t 200 $ip
turnutils_peer -L $ip -p 3480 >/dev/null 2>&1 &
ready peer 10 grep -qi ":0D98 " /proc/net/udp
secret=TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT_
cred() { printf %s "$1" | openssl dgst -sha1 -hmac "$2" -binary | base64; }
# Counts the runs that got all 40 echoes back; on a miss, what uclient said goes to stderr.
relay() {
  out=$(timeout 15 turnutils_uclient -e "$1" -r 3480 -n 20 -m 1 -u "$2" -w "$3" $ip 2>&1)
  n=$(printf "%s
" "$out" | grep -c "tot_recv_msgs=40" || true)
  [ "$n" = "$4" ] || printf "%s
" "$out" | tail -8 >&2
  echo "$n"
}
u="$(( $(date +%s) + 86400 )):mb_abcdefghijklmnop"
[ "$(relay $ip "$u" "$(cred "$u" $secret)" 1)" = 1 ] || fail "minted credential relays to the mixer"
[ "$(relay $ip "$u" "$(cred "$u" other-secret)" 0)" = 0 ] || fail "another node'"'"'s credential is refused"
old="$(( $(date +%s) - 10 )):mb_abcdefghijklmnop"
[ "$(relay $ip "$old" "$(cred "$old" $secret)" 0)" = 0 ] || fail "an expired credential is refused"
[ "$(relay 169.254.169.254 "$u" "$(cred "$u" $secret)" 0)" = 0 ] || fail "no relay to the metadata service"
[ "$(relay 10.1.2.3 "$u" "$(cred "$u" $secret)" 0)" = 0 ] || fail "no relay into the VPC"
echo "turn auth ok"'
docker kill --signal=USR2 connect-turn-test >/dev/null
# Wait (bounded) for the reload to be logged rather than a fixed time.
for _ in $(seq 100); do
	docker logs connect-turn-test 2>&1 | grep -qi "Reloading TLS certificates" && break
	sleep 0.1
done
logs=$(docker logs connect-turn-test 2>&1)
[[ "$(docker inspect -f '{{.State.Running}}' connect-turn-test)" == true ]] || {
	echo "$logs" | tail -20
	echo "FAIL: coturn exited"
	exit 1
}
echo "$logs" | grep -q "Certificate file found: /w/tls/cert.pem" || {
	echo "FAIL: coturn did not load the certificate"
	exit 1
}
echo "$logs" | grep -qi "Reloading TLS certificates" || {
	echo "FAIL: coturn did not reload on SIGUSR2"
	exit 1
}
if echo "$logs" | grep -iE "unknown (option|parameter)|Bad configuration|deprecated"; then
	echo "FAIL: coturn rejected a config line"
	exit 1
fi
echo "coturn ok"
echo ALL NODE CHECKS PASSED
