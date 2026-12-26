#!/bin/bash
# User data of the AMI builder (template: build-ami.sh fills the @...@ values). Runs once as root
# on a fresh Amazon Linux 2023 instance, then powers it off; build-ami.sh reads the verdict from the
# serial console and images the stopped instance. Nothing here is secret: the repository is
# public and no credential is on the builder.

set -euo pipefail
REF=@REF@
log=/var/log/corevideo-connect-ami-build.log
exec > >(tee -a "$log") 2>&1
verdict() {
	echo "$1" >/dev/console || true
	echo "$1"
	sync
	shutdown -h now
}
trap 'verdict "CONNECT-AMI-BUILD-FAILED $REF (line $LINENO)"' ERR

dnf install -y -q docker git jq
systemctl enable --now docker
# No SSH on nodes (no key pair and no inbound rule anyway): not even the daemon.
systemctl disable --now sshd.service

# The commit, exactly.
git clone --quiet --filter=blob:none @REPO_URL@ /root/src
cd /root/src
git checkout --quiet --detach "$REF"
[[ "$(git rev-parse HEAD)" == "$REF" ]]

# Images: ours built here (server, Caddy), coturn by digest, all tagged :node for the units (--pull=never).
docker build -f infra/node/Dockerfile --build-arg GIT_SHA="$REF" -t corevideo-connect/server:node .
# Caddy with the layer4 app (TURN over TLS on 443), built here from pinned versions and digests.
docker build -t corevideo-connect/caddy:node infra/node/caddy
docker run --rm corevideo-connect/caddy:node caddy list-modules | grep -qx caddy.listeners.layer4
docker run --rm corevideo-connect/caddy:node caddy build-info # module versions, in the build log
docker pull -q "@COTURN_IMAGE@"
docker tag "@COTURN_IMAGE@" corevideo-connect/coturn:node
smoke=$(docker run --rm corevideo-connect/server:node 2>&1 || true)
grep -q "CONNECT_PUBLIC_IP is required" <<<"$smoke"

# Files.
install -d -m 0755 /etc/corevideo-connect /usr/local/libexec/corevideo-connect /etc/systemd/journald.conf.d
install -m 0644 infra/node/node.conf /etc/corevideo-connect/node.conf
install -m 0644 infra/node/Caddyfile /etc/corevideo-connect/Caddyfile
install -m 0644 infra/node/turnserver.conf /etc/corevideo-connect/turnserver.conf.in
install -m 0755 infra/node/boot.sh infra/node/turn-certs.sh /usr/local/libexec/corevideo-connect/
install -m 0644 infra/node/sysctl.conf /etc/sysctl.d/90-corevideo-connect.conf
install -m 0644 infra/node/journald/90-corevideo-connect.conf /etc/systemd/journald.conf.d/
install -m 0644 infra/node/systemd/* /etc/systemd/system/
install -d -m 0700 /var/lib/corevideo-connect /var/lib/caddy
echo "$REF" >/etc/corevideo-connect/ref
systemctl daemon-reload
systemctl enable docker.service corevideo-connect-boot.service corevideo-connect-server.service \
	corevideo-connect-caddy.service corevideo-connect-turn.service corevideo-connect-turn-certs.timer

# Clean: no build cache, no sources, no per-instance identity in the image.
cd /
rm -rf /root/src
docker builder prune -af >/dev/null
docker image prune -f >/dev/null
dnf clean all -q
cloud-init clean --logs
truncate -s 0 /etc/machine-id
rm -f /etc/ssh/ssh_host_*

trap - ERR
verdict "CONNECT-AMI-BUILD-OK $REF"
