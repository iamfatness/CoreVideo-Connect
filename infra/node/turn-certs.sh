#!/bin/bash
# Gives coturn the node's TLS certificate (for turns: on 5349) from Caddy's store.
#
#   turn-certs.sh --wait <seconds>   before coturn starts (corevideo-connect-turn.service)
#   turn-certs.sh                    every minute (corevideo-connect-turn-certs.timer)
#
# Copies the leaf certificate and key Caddy obtained for n-<id>.<domain> to
# /var/lib/corevideo-connect/turn-tls/{cert,key}.pem (owner nobody, mode 0400) when they changed.
# On a change with coturn running: SIGUSR2 (coturn reloads its TLS certificates and keeps every
# allocation) when it already had a certificate; when it started without one (a first boot where
# Caddy took longer than the wait), a restart, but only while the mixer has no sessions (never on
# air: a restart drops relayed clients); otherwise the next run tries again.
#
# --wait: Caddy usually has the certificate within a minute of first boot (DNS is written when the
# node reports); after the wait coturn starts without TLS (3478 UDP/TCP still work) and the
# timer finishes the job.

set -euo pipefail
umask 077

STATE=${CONNECT_STATE:-/var/lib/corevideo-connect}
RUN=${CONNECT_RUN:-/run/corevideo-connect}
CADDY_DATA=${CONNECT_CADDY_DATA:-/var/lib/caddy}
TURN_UID=${CONNECT_TURN_UID:-65534}
DOCKER=${CONNECT_DOCKER:-docker}
NO_TLS_MARK="$RUN/turn-started-without-tls"

wait_s=0
if [[ "${1:-}" == "--wait" ]]; then
	wait_s=${2:?--wait needs seconds}
fi

host=$(cat "$RUN/host")
[[ "$host" =~ ^n-[a-z2-7]{16}\.[a-z0-9.-]+$ ]] || {
	echo "turn-certs: bad host $host" >&2
	exit 1
}

find_cert() {
	# No store yet (Caddy has not run) is not an error.
	{ find "$CADDY_DATA/caddy/certificates" -path "*/$host/$host.crt" -type f 2>/dev/null || true; } | head -n 1
}

deadline=$((SECONDS + wait_s))
crt=$(find_cert)
while [[ -z "$crt" && $SECONDS -lt $deadline ]]; do
	sleep 5
	crt=$(find_cert)
done

out="$STATE/turn-tls"
mkdir -p "$out"
chmod 0755 "$out"

if [[ -z "$crt" ]]; then
	echo "turn-certs: no certificate for $host yet; coturn runs without TLS until one exists" >&2
	if [[ "$wait_s" -gt 0 ]]; then
		touch "$NO_TLS_MARK"
	fi
	exit 0
fi
key="${crt%.crt}.key"

if cmp -s "$crt" "$out/cert.pem" && cmp -s "$key" "$out/key.pem"; then
	# Unchanged; a coturn still without TLS gets its restart once the mixer is empty.
	[[ -e "$NO_TLS_MARK" ]] || exit 0
fi
install -m 0400 -o "$TURN_UID" -g 0 "$crt" "$out/cert.pem.tmp"
install -m 0400 -o "$TURN_UID" -g 0 "$key" "$out/key.pem.tmp"
mv -f "$out/cert.pem.tmp" "$out/cert.pem"
mv -f "$out/key.pem.tmp" "$out/key.pem"
echo "turn-certs: certificate for $host updated" >&2

if [[ "$wait_s" -gt 0 ]]; then
	rm -f "$NO_TLS_MARK" # coturn is about to start with it
	exit 0
fi
if ! "$DOCKER" inspect -f '{{.State.Running}}' connect-turn 2>/dev/null | grep -q true; then
	exit 0
fi
if [[ -e "$NO_TLS_MARK" ]]; then
	secret=$(sed -n 's/^CONNECT_NODE_SECRET=//p' "$RUN/server.env")
	sessions=$(curl -sf --max-time 3 -H "authorization: Bearer $secret" http://127.0.0.1:8080/internal/stats | jq -er '.sessions') || sessions=unknown
	if [[ "$sessions" != 0 ]]; then
		echo "turn-certs: coturn needs a restart for TLS; waiting for zero sessions (now $sessions)" >&2
		exit 0
	fi
	rm -f "$NO_TLS_MARK"
	echo "turn-certs: coturn started without TLS; restarting it with the certificate" >&2
	systemctl restart corevideo-connect-turn.service
else
	"$DOCKER" kill --signal=USR2 connect-turn >/dev/null
	echo "turn-certs: coturn reloads its certificate" >&2
fi
