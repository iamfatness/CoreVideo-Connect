#!/bin/bash
# corevideo-connect-boot.service: runs on every boot of a cloud node, before the server, Caddy and
# coturn (infra/node/README.md).
#
# First boot: reads the single-use bootstrap code from the instance user data (IMDSv2), exchanges
# it at POST {worker}/internal/nodes/bootstrap {code, caps} for {node_id, secret, turn_secret}
# (caps: what this image serves, CONNECT_NODE_CAPS in node.conf, e.g. turns_443 = TURN over TLS on
# the 443 front; a Worker from before caps answers 400 and is asked again without them), and keeps them in
# /var/lib/corevideo-connect/node.env (root only, mode 0600). Later boots (stop/start) find that file
# and never bootstrap again: the code is spent and the secret persists on the instance disk.
#
# Every boot: reads the public and private IPv4 (they change on start), and writes the runtime
# files under /run/corevideo-connect (tmpfs, root only):
#   server.env       CONNECT_* for connect-server (docker --env-file)
#   caddy.env        CONNECT_NODE_HOST, and CONNECT_TURN_TCP (coturn's TCP listener on the private
#                    address, where the 443 front sends TURN over TLS) for Caddy
#   turnserver.conf  coturn config rendered from /etc/corevideo-connect/turnserver.conf.in
#
# Any failure exits non-zero, so the units that need this one never start half configured (the
# capacity manager then flags the node boot_timeout and stops it). A 401 from bootstrap means the
# code was already used or expired: retrying cannot help, so it fails at once (429 and 5xx retry).
#
# Paths and endpoints can be overridden for the local test (infra/node/test/boot-test.sh):
# CONNECT_ETC, CONNECT_STATE, CONNECT_RUN, IMDS_URL, CONNECT_TURN_UID.

set -euo pipefail
umask 077

ETC=${CONNECT_ETC:-/etc/corevideo-connect}
STATE=${CONNECT_STATE:-/var/lib/corevideo-connect}
RUN=${CONNECT_RUN:-/run/corevideo-connect}
IMDS=${IMDS_URL:-http://169.254.169.254}
# coturn's user in the coturn/coturn image (nobody).
TURN_UID=${CONNECT_TURN_UID:-65534}

log() { echo "corevideo-connect-boot: $*" >&2; }
die() {
	log "FATAL: $*"
	exit 1
}

# shellcheck source=/dev/null
. "$ETC/node.conf"
: "${CONNECT_WORKER_URL:?node.conf sets CONNECT_WORKER_URL}"
: "${CONNECT_NODE_DOMAIN:?node.conf sets CONNECT_NODE_DOMAIN}"
WORKER=${CONNECT_WORKER_URL%/}
case "$WORKER" in
https://*) ;;
http://127.0.0.1:* | http://localhost:*) ;; # local test only
*) die "CONNECT_WORKER_URL must be https: $WORKER" ;;
esac
[[ "$CONNECT_NODE_DOMAIN" =~ ^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$ ]] ||
	die "CONNECT_NODE_DOMAIN is not a domain"
# What this image serves beyond the base (node.conf), told to the Worker once, at bootstrap.
CAPS_JSON=""
for cap in ${CONNECT_NODE_CAPS:-}; do
	[[ "$cap" =~ ^[a-z0-9_]{1,32}$ ]] || die "CONNECT_NODE_CAPS: not a capability name: $cap"
	CAPS_JSON+="${CAPS_JSON:+,}\"$cap\""
done

# ---- IMDSv2 ----

imds_token() {
	local i
	for i in $(seq 1 30); do
		if curl -sf --max-time 2 -X PUT "$IMDS/latest/api/token" \
			-H "X-aws-ec2-metadata-token-ttl-seconds: 300"; then
			return 0
		fi
		sleep 2
	done
	die "no IMDSv2 token after 60 s"
}
TOKEN=$(imds_token)

imds() {
	curl -sf --max-time 5 -H "X-aws-ec2-metadata-token: $TOKEN" "$IMDS/latest/$1"
}

ipv4() { [[ "$1" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]]; }

# ---- first boot: bootstrap ----

mkdir -p "$STATE" "$RUN"
chmod 0700 "$STATE" "$RUN"

if [[ ! -s "$STATE/node.env" ]]; then
	code=$(imds user-data | tr -d '[:space:]' | tr '[:upper:]' '[:lower:]') || die "no user data"
	[[ "$code" =~ ^[a-z2-7]{26}$ ]] || die "user data is not a bootstrap code"
	body="$RUN/bootstrap.json"
	status=""
	for i in $(seq 1 20); do
		# The code goes in the body (never a URL); only a network failure is retried.
		request="{\"code\":\"$code\"${CAPS_JSON:+,\"caps\":[$CAPS_JSON]}}"
		if status=$(curl -s -o "$body" -w '%{http_code}' --max-time 15 \
			-X POST -H 'content-type: application/json' \
			--data "$request" "$WORKER/internal/nodes/bootstrap"); then
			# A Worker from before caps refuses the field (400) before it claims the code: ask
			# again without it. The node then works as before and is never offered for what it
			# declared (the Worker records caps only from this request).
			if [[ "$status" == 400 && -n "$CAPS_JSON" ]]; then
				log "bootstrap: the Worker refused caps [$CAPS_JSON] (400); asking again without them"
				CAPS_JSON=""
				continue
			fi
			# 200, or a refusal retrying cannot change (401 spent or expired code, 400); 429 and
			# 5xx (a misconfigured Worker refuses before spending the code) are retried.
			[[ "$status" == 200 || ("$status" == 4* && "$status" != 429) ]] && break
		fi
		log "bootstrap attempt $i: ${status:-no answer}; retrying"
		sleep $((i < 6 ? 5 : 15))
	done
	[[ "$status" == 200 ]] || die "bootstrap refused: HTTP ${status:-none} $(head -c 200 "$body" 2>/dev/null)"
	node_id=$(jq -er '.node_id' "$body")
	secret=$(jq -er '.secret' "$body")
	turn_secret=$(jq -er '.turn_secret' "$body")
	rm -f "$body"
	[[ "$node_id" =~ ^[a-z2-7]{16}$ ]] || die "bootstrap answer: bad node_id"
	[[ "$secret" =~ ^[A-Za-z0-9_-]{43}$ ]] || die "bootstrap answer: bad secret"
	[[ "$turn_secret" =~ ^[A-Za-z0-9_-]{43}$ ]] || die "bootstrap answer: bad turn_secret"
	printf 'CONNECT_NODE_ID=%s\nCONNECT_NODE_SECRET=%s\nCONNECT_TURN_SECRET=%s\n' \
		"$node_id" "$secret" "$turn_secret" >"$STATE/node.env.tmp"
	chmod 0600 "$STATE/node.env.tmp"
	sync "$STATE/node.env.tmp"
	mv -f "$STATE/node.env.tmp" "$STATE/node.env"
	log "bootstrapped as node $node_id"
fi

# Read the three values without sourcing (the file is data, not code).
val() { sed -n "s/^$1=//p" "$STATE/node.env" | head -n 1; }
NODE_ID=$(val CONNECT_NODE_ID)
NODE_SECRET=$(val CONNECT_NODE_SECRET)
TURN_SECRET=$(val CONNECT_TURN_SECRET)
[[ "$NODE_ID" =~ ^[a-z2-7]{16}$ && "$NODE_SECRET" =~ ^[A-Za-z0-9_-]{43}$ && "$TURN_SECRET" =~ ^[A-Za-z0-9_-]{43}$ ]] ||
	die "$STATE/node.env is damaged; this node must be replaced (servers forget)"

# ---- every boot: addresses and runtime files ----

PUBLIC_IP=$(imds meta-data/public-ipv4) || die "no public IPv4 (the subnet must assign one)"
PRIVATE_IP=$(imds meta-data/local-ipv4) || die "no private IPv4"
ipv4 "$PUBLIC_IP" || die "public IPv4 is not an address: $PUBLIC_IP"
ipv4 "$PRIVATE_IP" || die "private IPv4 is not an address: $PRIVATE_IP"
HOST="n-$NODE_ID.$CONNECT_NODE_DOMAIN"

write() { # write <file> <mode> <owner> ; content on stdin, replaced atomically
	cat >"$1.tmp"
	chmod "$2" "$1.tmp"
	chown "$3" "$1.tmp"
	mv -f "$1.tmp" "$1"
}

write "$RUN/server.env" 0600 0:0 <<EOF
CONNECT_NODE_ID=$NODE_ID
CONNECT_NODE_SECRET=$NODE_SECRET
CONNECT_PUBLIC_IP=$PUBLIC_IP
CONNECT_WORKER_URL=$WORKER
CONNECT_JWKS_URL=$WORKER/.well-known/jwks.json
CONNECT_HTTP_ADDR=127.0.0.1:8080
CONNECT_UDP_ADDR=0.0.0.0:40000
EOF

write "$RUN/caddy.env" 0600 0:0 <<EOF
CONNECT_NODE_HOST=$HOST
CONNECT_TURN_TCP=$PRIVATE_IP:3478
EOF

# Every substituted value was checked above against a pattern without sed metacharacters.
sed -e "s/@PUBLIC_IP@/$PUBLIC_IP/g" -e "s/@PRIVATE_IP@/$PRIVATE_IP/g" \
	-e "s/@HOST@/$HOST/g" -e "s/@REALM@/$CONNECT_NODE_DOMAIN/g" \
	-e "s/@TURN_SECRET@/$TURN_SECRET/g" "$ETC/turnserver.conf.in" |
	write "$RUN/turnserver.conf" 0400 "$TURN_UID:0"
if grep -q '@[A-Z_]*@' "$RUN/turnserver.conf"; then
	die "turnserver.conf has unfilled values"
fi

echo "$HOST" | write "$RUN/host" 0644 0:0
log "node $NODE_ID up as $HOST ($PUBLIC_IP, private $PRIVATE_IP)"
