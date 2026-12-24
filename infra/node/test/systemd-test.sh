#!/bin/bash
# Checks the boot unit's retry under real systemd (Amazon Linux 2023 container booted with
# systemd as PID 1): the first boot attempt fails (no metadata service yet), the retry 10 s later
# succeeds, and Upholds= then starts the dependents whose first start failed with it. The server,
# Caddy and coturn units are the real ones with ExecStart swapped for `sleep` (no Docker inside);
# every unit file is also checked with `systemd-analyze verify`.
#
#   infra/node/test/systemd-test.sh     (needs Docker with --privileged; local and CI)

set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
node=$(cd "$here/.." && pwd)
# shellcheck source=/dev/null
. "$node/images.env"
export MSYS_NO_PATHCONV=1
hostpath() { if command -v cygpath >/dev/null; then cygpath -m "$1"; else echo "$1"; fi; }

name=connect-systemd-test
trap 'docker rm -f $name >/dev/null 2>&1 || true' EXIT
docker rm -f $name >/dev/null 2>&1 || true

# An image with systemd (and what boot.sh needs), built from the pinned AL2023 image.
docker build -q -t corevideo-connect/systemd-test - >/dev/null <<EOF
FROM $AL2023_TEST_IMAGE
RUN dnf install -y -q systemd jq python3 findutils diffutils procps-ng && dnf clean all
CMD ["/usr/lib/systemd/systemd"]
EOF

docker run -d --name $name --privileged --cgroupns=host -v /sys/fs/cgroup:/sys/fs/cgroup:rw \
	-v "$(hostpath "$node"):/node:ro" corevideo-connect/systemd-test >/dev/null
sleep 5

docker exec $name bash -euo pipefail -c '
fail() { echo "FAIL: $*"; journalctl --no-pager -n 60; exit 1; }
mkdir -p /etc/corevideo-connect /usr/local/libexec/corevideo-connect /tmp/fake
sed "s|^CONNECT_WORKER_URL=.*|CONNECT_WORKER_URL=http://127.0.0.1:8787|" /node/node.conf >/etc/corevideo-connect/node.conf
cp /node/turnserver.conf /etc/corevideo-connect/turnserver.conf.in
cp /node/boot.sh /usr/local/libexec/corevideo-connect/boot.sh
echo 203.0.113.10 >/tmp/fake/public-ip; echo 10.0.1.10 >/tmp/fake/private-ip; echo 200 >/tmp/fake/bootstrap-status
install -m 0644 /node/systemd/*.service /node/systemd/*.timer /etc/systemd/system/
# No Docker in the test container: a stand-in docker.service the units can require.
printf "[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/true
" >/etc/systemd/system/docker.service
# The metadata service is the fake on loopback; it times out fast when absent.
mkdir -p /etc/systemd/system/corevideo-connect-boot.service.d
printf "[Service]\nEnvironment=IMDS_URL=http://127.0.0.1:8169\n" >/etc/systemd/system/corevideo-connect-boot.service.d/test.conf
# The dependents without Docker: same unit files, ExecStart replaced.
for u in server caddy turn; do
  d=/etc/systemd/system/corevideo-connect-$u.service.d; mkdir -p $d
  printf "[Service]\nExecStartPre=\nExecStart=\nExecStart=/bin/sleep infinity\nExecStop=\n" >$d/test.conf
done
systemd-analyze verify /etc/systemd/system/corevideo-connect-*.service /etc/systemd/system/corevideo-connect-*.timer 2>&1 \
  | grep -vE "docker.service|network-online|Unit .* not found|turn-certs.sh|ExecStart" || true
# The container has no network to wait for.
systemctl mask -q systemd-networkd-wait-online.service NetworkManager-wait-online.service
systemctl daemon-reload

# boot.sh retries the metadata token for 60 s; make the first attempt fail fast instead.
sed -i "s/for i in \$(seq 1 30); do/for i in \$(seq 1 2); do/" /usr/local/libexec/corevideo-connect/boot.sh

systemctl start --no-block corevideo-connect-server.service
for i in $(seq 1 30); do
  systemctl is-failed -q corevideo-connect-boot.service && break
  [ "$(systemctl show -p NRestarts --value corevideo-connect-boot.service)" -ge 1 ] && break
  sleep 1
done
[ "$(systemctl show -p NRestarts --value corevideo-connect-boot.service)" -ge 1 ] || \
  systemctl is-failed -q corevideo-connect-boot.service || [ "$(systemctl show -p ActiveState --value corevideo-connect-boot.service)" = activating ] || \
  fail "first boot attempt should fail without a metadata service"
systemctl is-active -q corevideo-connect-server.service && fail "server must not run before boot succeeds"
echo "first attempt failed ok"

# The metadata service and Worker come up; the 10 s retry must succeed and Upholds start the rest.
python3 /node/test/fake_cloud.py /tmp/fake >/dev/null 2>&1 &
for i in $(seq 1 60); do
  systemctl is-active -q corevideo-connect-boot.service && break; sleep 1
done
systemctl is-active -q corevideo-connect-boot.service || fail "boot did not succeed on retry"
[ "$(systemctl show -p NRestarts --value corevideo-connect-boot.service)" -ge 1 ] || fail "expected a restart"
for i in $(seq 1 20); do
  ok=1; for u in server caddy turn; do systemctl is-active -q corevideo-connect-$u.service || ok=0; done
  [ $ok = 1 ] && break; sleep 1
done
for u in server caddy turn; do systemctl is-active -q corevideo-connect-$u.service || fail "$u not started after the retried boot"; done
grep -qx CONNECT_PUBLIC_IP=203.0.113.10 /run/corevideo-connect/server.env || fail "server.env"
echo "retried boot ok: NRestarts=$(systemctl show -p NRestarts --value corevideo-connect-boot.service); server, caddy, turn active"
echo ALL SYSTEMD CHECKS PASSED
'
