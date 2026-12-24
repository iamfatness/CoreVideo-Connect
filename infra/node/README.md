# Cloud mixer nodes

A node is one EC2 `c7i.large` in `us-east-1` running `connect-server`, Caddy and coturn, launched,
started, stopped and terminated only by the Connect Worker's capacity manager
(`services/connect/src/alloc/`, spec section 5) from the Connect launch template. Nothing here is
applied without the owner's yes (plan Task 11 step 2); every script refuses to run without
`--dry-run` (prints every AWS call, calls nothing) or `--yes`.

## What runs on a node

| Unit | What |
|---|---|
| `corevideo-connect-boot.service` | `boot.sh`: first boot exchanges the bootstrap code, every boot writes the runtime config |
| `corevideo-connect-server.service` | `connect-server` (image `corevideo-connect/server:node`), host network: UDP 40000 media, 127.0.0.1:8080 HTTP |
| `corevideo-connect-caddy.service` | Caddy: TLS on 443 for `n-<id>.connect.corevideo.io`, proxies `/ws` and `/internal/*` to 127.0.0.1:8080 (`Caddyfile`) |
| `corevideo-connect-turn.service` | coturn: TURN on 3478 UDP/TCP and 5349 TLS (`turnserver.conf`) |
| `corevideo-connect-turn-certs.timer` | every minute, `turn-certs.sh` hands Caddy's certificate to coturn (SIGUSR2 reload) |

All three images are in the AMI (built or pulled on the builder at bake time; units run `--pull=never`): a node
never talks to a registry, so it needs no IAM role. Third-party images are pinned by digest in
`images.env`.

### Boot and secrets

The Worker launches with user data = the node's single-use bootstrap code (26 characters, valid 10
minutes; `services/connect/src/alloc/aws.ts`). On first boot `boot.sh` reads it over IMDSv2, posts
it to `POST https://connect.corevideo.io/internal/nodes/bootstrap {code}` and gets
`{node_id, secret, turn_secret}`, which it keeps in `/var/lib/corevideo-connect/node.env` (root, 0600,
on the instance disk). On every boot it reads the public and private IPv4 from IMDSv2 (the public
one changes on each start) and writes `/run/corevideo-connect/` (tmpfs, root only):
`server.env` (`CONNECT_NODE_ID`, `CONNECT_NODE_SECRET`, `CONNECT_PUBLIC_IP`, Worker and JWKS URLs),
`caddy.env` and the rendered `turnserver.conf`. A stopped and started node finds `node.env` and
never bootstraps again (its code is spent). A 401 from bootstrap fails the boot at once and loudly;
the capacity manager then flags the node `boot_timeout` and stops it (`servers forget` drops it).

No secret is ever in git or in the AMI: the node secret and the TURN secret exist only on that
instance (and are derivable only by the Worker, from `NODE_SECRET_KEY`).

### TURN

coturn uses the TURN REST API scheme (`use-auth-secret`). Its shared secret is the node's own
`turn_secret` (HMAC of `NODE_SECRET_KEY` and the node id under a TURN label, so it reveals nothing
about the node secret and differs per node). Every join answer is `{node, token, ice}` where `ice`
is `[{urls: [turn:<node>:3478?transport=udp, turn:<node>:3478?transport=tcp,
turns:<node>:5349?transport=tcp], username: "<expiry>:<member>", credential}]`
(`services/connect/src/turn.ts`, 24 h life: a TURN allocation refreshes against the credential it
was made with for the whole session). The web client passes it to its `RTCPeerConnection`. The
static node of local dev and e2e gets `ice: []`.

coturn relays only to this node's own public address (every other peer, the metadata service and
the VPC included, is denied), so the node is never an open relay. Quotas: `user-quota=48` per member
(2 devices x ~3 allocations per Chrome peer connection x 8 quick rejoins while old allocations
linger) and `total-quota=1200` per node (100 members x 2 x 3 x 2); reasoning in `turnserver.conf`. Its TLS certificate is Caddy's,
copied by `turn-certs.sh`; renewals reach it by SIGUSR2 without dropping allocations.

### Real time

The media and `udp-rx` threads ask for `SCHED_FIFO` (50 and 51), the media thread also sets a 1 µs
timer slack, and the encode pool (one worker per core) is set to `SCHED_OTHER`
(`crates/connect-server/src/media/clock.rs`). The image runs as a non-root user, and a non-root
process may use `SCHED_FIFO` up to its `RLIMIT_RTPRIO`, so the unit runs the container with
`--ulimit rtprio=60` (Docker gives non-root container processes no effective capabilities, so the
systemd `AmbientCapabilities=CAP_SYS_NICE` of a bare service does not apply). If the kernel refuses
anyway, the server logs one warning and runs at default priority; `GET /internal/stats` reports
`"rt": "realtime" | "default"`. `sysctl.conf` raises socket buffers for the shared media socket.

### Looking at a node

There is no SSH and no Session Manager (no instance profile). The journal is forwarded to the serial
console (`journald/90-corevideo-connect.conf`):

```sh
aws ec2 get-console-output --latest --instance-id <i-...> --query Output --output text
```

`GET https://n-<id>.connect.corevideo.io/internal/stats` with `Authorization: Bearer <node secret>`
answers `{ticks, overruns, sessions, shows, rt, encodes, max_jitter_extra, phase_ns}`:
`max_jitter_extra` is the largest server jitter-buffer extra delay seen (frames of 10 ms, 0-3); `encodes` counts Opus encodes
(one per distinct mix per tick) and `phase_ns` the time spent in each tick phase (`decode`, `mix`,
`encode`, `send`, `rest`, and `input`: packets and commands handled between ticks), all shows,
nanoseconds; difference two reads to see where a tick goes. The node secret is
`base64url(HMAC-SHA256(NODE_SECRET_KEY, "corevideo-connect node secret v1:<id>"))`:

```sh
# The key is read from a prompt inside Python: it is never on a command line (argv is visible to
# other users) or in a file.
python3 -c 'import base64,getpass,hashlib,hmac,sys
k = getpass.getpass("NODE_SECRET_KEY: ").encode()
m = ("corevideo-connect node secret v1:" + sys.argv[1]).encode()
print(base64.urlsafe_b64encode(hmac.new(k, m, hashlib.sha256).digest()).decode().rstrip("="))' <node id>
```

## Building and rolling the image

Operator credentials (`AWS_PROFILE`), never the Worker's Connect-only key. The commit must be pushed:
the builder clones the public repository at it.

```sh
infra/node/build-ami.sh --dry-run            # then --yes, with the owner's go
infra/node/launch-template.sh --dry-run --ami <ami-...>   # then --yes
```

`build-ami.sh` launches a builder (`c7i.xlarge`, latest Amazon Linux 2023 from the public SSM
parameter, no key pair, no instance profile, a security group with no inbound rules) whose user data
(`builder-user-data.sh`) builds `Dockerfile` at the commit, pulls Caddy and coturn by digest,
installs Docker, the units and scripts, cleans up (no build cache, sources, cloud-init state, machine
id or host keys) and powers off, printing `CONNECT-AMI-BUILD-OK <commit>` on the serial console.
The script then images the stopped builder and deletes the builder and its security group (the
builder is also terminated on any failure).

`launch-template.sh` first checks (read-only) that the account's default EBS key is
`alias/aws/ebs`: the Worker's IAM user has no KMS permissions, and only the AWS-managed key lets EC2
use it for every principal of the account. Otherwise it stops and names the KMS grants needed. It
then creates security group `corevideo-connect-node` (443/tcp, 3478/udp+tcp,
5349/tcp, 40000/udp from anywhere; nothing else) and launch template `corevideo-connect-node`
(`c7i.large`, the AMI, a default subnet in a zone offering `c7i.large`, public IPv4, 16 GB gp3 encrypted with the account's default `aws/ebs` key,
IMDSv2 required with hop limit 1, stop on shutdown, no instance profile, no `TagSpecifications`),
and prints the template id and ARN to substitute into `infra/aws/iam-policy.json` and the Worker
var `AWS_LAUNCH_TEMPLATE_ID`. Rolling: run both again; the template gets a new version with the new
AMI as its default, which every later launch uses. Running nodes keep their image until replaced
(`servers forget` a stopped node; a node is never stopped with sessions).

AWS resources the scripts create:

| Script | Resource | Tag | Lives |
|---|---|---|---|
| `build-ami.sh` | security group `corevideo-connect-builder-<sha7>-<time>` (no inbound) | `corevideo-connect=builder` | deleted at the end |
| `build-ami.sh` | builder instance (`c7i.xlarge`) and its 16 GB gp3 volume (encrypted, `aws/ebs`) | `corevideo-connect=builder` | terminated at the end |
| `build-ami.sh` | AMI `corevideo-connect-node-<sha7>-<time>` and its EBS snapshot (encrypted) | `corevideo-connect=node`, `corevideo-connect-ref=<commit>` | kept |
| `launch-template.sh` | security group `corevideo-connect-node` (5 inbound rules) | `corevideo-connect=node` | kept |
| `launch-template.sh` | launch template `corevideo-connect-node` (or a new version of it) | `corevideo-connect=node` | kept |

Nodes themselves are launched only by the Worker.

Old images are not pruned automatically. After a roll, once no node runs an old image and the
launch template's default version names the new one, remove the old AMI and its snapshot:

```sh
aws ec2 describe-images --owners self --filters Name=tag:corevideo-connect,Values=node \
  --query 'Images[].[ImageId,Name,BlockDeviceMappings[0].Ebs.SnapshotId]' --output text
aws ec2 describe-instances --filters Name=tag:corevideo-connect,Values=node \
  --query 'Reservations[].Instances[].[InstanceId,ImageId,State.Name]' --output text   # still in use?
aws ec2 deregister-image --image-id <old ami>
aws ec2 delete-snapshot --snapshot-id <its snapshot>
```

Never deregister an image a node (running or stopped) still uses: starting a stopped node does not
need the AMI, but replacing one from the template does.

## Tests

- `infra/node/test/boot-test.sh` (Docker, no cloud; CI job `node image`): `boot.sh` and
  `turn-certs.sh` in Amazon Linux 2023 against a fake IMDSv2 and Worker (first boot, stop/start with
  new IPs and a spent code, a spent code on a fresh disk, a damaged `node.env`), then coturn on the
  rendered config (each check runs once, after coturn answers STUN and the test peer's socket is
  bound; bounded polls, no fixed sleeps): it relays with a credential minted as the Worker mints it, refuses another node's
  or an expired credential and any peer but the mixer, loads the certificate and reloads it on
  SIGUSR2.
- `infra/node/test/systemd-test.sh` (Docker `--privileged`; CI job `node image`): every unit passes
  `systemd-analyze verify`, and under real systemd a boot that fails its first attempt (no metadata
  service) succeeds on the 10 s retry, after which `Upholds=` starts the server, Caddy and coturn units.
- `docker build -f infra/node/Dockerfile .` (CI job `node image`, never pushed).

## Measuring capacity

`connect-load` (`crates/connect-testclient`) joins listeners in steps of 20 (one in ten latches the
talk channel and sends Opus every 10 ms) and reads the node's tick and overrun counters
(`/internal/stats`) over a 2-minute window per step, stopping when overruns pass 0.1% of ticks.
Each step also prints the node's Opus encodes per tick (one per distinct mix: in the load shape,
one per talker plus one shared by every listener). `--limit-pct <p>` changes the overrun limit a
step may reach and `--require <n>` exits 1 unless a step of at least `n` clients passed (the CI
`node capacity smoke` job). `--distinct-mixes` makes every client listen at its own level, so no
two mixes match: one encode per client, the worst case.

**Capacity depends on mix diversity.** The node encodes once per distinct mix (listeners with the
same listen set, levels and pans share one encoder; talkers, IFB talent, feed publishers and
ducked listeners mix alone), and encoding is most of a tick. Measured 2026-12-24 in a Docker
container limited to 2 CPUs (desktop i7-14700K; a c7i.large encodes 2-3x slower, so expect less):

| Show shape | Members at <= 0.1% overruns |
|---|---|
| Load shape: one channel, 1 in 10 talking, listeners share one mix (11 encodes per 100 members) | a full 100-member show; 400 per node as 4 shows (500: CPU saturated) |
| Every mix distinct (`--distinct-mixes`, one encode per member) | 140 per node (100 in one show) |

CI gates on a 2-CPU-pinned runner at 1% overruns: 100 members in the load shape and 60 with
distinct mixes. Re-measure on a c7i.large before changing `servers settings --capacity`.

Against a cloud node (plan Task 11 step 3; run from a second instance in the same region): Connect
has no admin HTTP API, so the load shows (one channel, 100 guest members each, no guest slots) are
created on platform shows in manage.corevideo.io, with the fleet's maximum node count at 1 on the
Servers page so every load show lands on one node, and their guest links written to a codes file
(`[{show, member, code, link}]`). Then:

```sh
CONNECT_LOAD_NODE_SECRET=<node secret> connect-load run --worker https://connect.corevideo.io --codes codes.json
```

Against a local Connect Worker, `setup` and `teardown` create and revoke the load shows through the
dev harness (`tests/dev-harness`):

```sh
connect-load setup --harness http://127.0.0.1:8788 --shows 5 --out codes.json
connect-load teardown --harness http://127.0.0.1:8788 --codes codes.json
```

Locally (smoke):

```sh
CONNECT_LOAD_NODE_SECRET=local-load-secret-0123456789 cargo run --release -p connect-server --example load-node
CONNECT_LOAD_NODE_SECRET=local-load-secret-0123456789 cargo run --release -p connect-testclient --bin connect-load -- \
  run --node ws://127.0.0.1:18080/ws --test-key --max 120 --window-s 20
```
