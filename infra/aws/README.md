# AWS for Connect mixer nodes

The Connect Worker's capacity manager (`services/connect/src/alloc/`) starts, stops, launches and
terminates EC2 instances for mixer nodes. It holds one AWS access key, for an IAM user that can do
nothing else. Nothing here is applied without the owner's yes (plan Task 11, step 2).

## IAM user

Create an IAM user used only by the Connect Worker (no console access, one access key) and attach
`iam-policy.json` as its only policy, after replacing `ACCOUNT_ID` and `LAUNCH_TEMPLATE_ID`. It
allows exactly:

| Action | Scope |
|---|---|
| `ec2:DescribeInstances` | `*` (EC2 cannot scope Describe calls; the Worker filters on the tag) |
| `ec2:StartInstances`, `ec2:StopInstances`, `ec2:TerminateInstances` | instances tagged `corevideo-connect = node` only |
| `ec2:RunInstances` (every resource but the instance) | only from the Connect launch template, and only resources the template itself names (`ec2:LaunchTemplate` + `ec2:IsLaunchTemplateResource = true`): the request cannot override the AMI, subnet, security group, network interface or volumes |
| `ec2:RunInstances` (the instance) | only from the Connect launch template and only `ec2:InstanceType = c7i.large` (a separate statement, because condition keys differ per resource type) |
| `ec2:CreateTags` | only as part of `RunInstances` (`ec2:CreateAction = RunInstances`), so the key cannot tag any other instance into reach |

Store the key as Worker secrets `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`
(`wrangler secret put`). `services/connect/test/alloc/aws.test.ts` fails if the policy gains an
action or loses a condition.

## Launch template

`infra/node/launch-template.sh` creates it (and the security group) from the AMI that
`infra/node/build-ami.sh` bakes, and prints the id and ARN for this policy; both are `--dry-run`
unless run with `--yes`.

One template in `us-east-1` (`AWS_REGION`), its id in the Worker var `AWS_LAUNCH_TEMPLATE_ID`. It
carries everything about the instance: instance type (`c7i.large`), AMI, subnet, security group
(443/tcp, 3478/udp+tcp, 5349/tcp, 40000/udp), disk, and no instance profile (an instance profile would
need `iam:PassRole`, which the policy does not grant). The template must not carry `TagSpecifications`
for volumes (or network interfaces): the policy allows `CreateTags` on instances only, so such a template
would make every launch fail. If the instance type changes, change `ec2:InstanceType` in the policy in
the same change. `RunInstances` from the Worker sends only:

- `LaunchTemplate.LaunchTemplateId`, `MinCount = MaxCount = 1`
- `ClientToken = connect-node-<node id>` (a retried launch returns the same instance)
- `UserData` = base64 of the node's single-use bootstrap code (26 characters, valid 10 minutes);
  `infra/node/boot.sh` exchanges it at `POST /internal/nodes/bootstrap` for the node id, node secret
  and TURN secret (`infra/node/README.md`)
- tags `corevideo-connect = node` and `corevideo-connect-node = <node id>`

## Spend limits

- `max_nodes` (default 10, set on the Servers page in Manage: ConnectAdmin `putFleetSettings`) caps the nodes that exist (any state but
  terminated), across all regions; it is checked in the same SQL statement that creates a node, and
  starting a stopped node is refused once `max_nodes` nodes are billed.
- A failed launch is retried once, then flagged (`launch_failed`); a node that never reports within 10
  minutes is flagged (`boot_timeout`) and stopped (no client was ever sent to it), and never reused as
  the spare. Either pauses automatic launches in that region for 30 minutes.
- `servers forget <node>` drops a node that never reported since its last launch or start, or whose
  instance is stopped or gone, and terminates the instance if it still exists, so it stops counting
  towards `max_nodes`.
- Instances carrying the Connect tag that no live node row owns are terminated only when they never
  bootstrapped (or are already stopped); anything else is raised as an `untracked_instance` alert.
- Set an AWS billing alarm at an amount the owner picks (Task 11).

## DNS

Each node is `n-<id>.connect.corevideo.io`, an A record (DNS only, TTL 60) the Worker rewrites when the
node's public IP changes on start. A started node whose address changed is answered `ready` only 70 s
(the TTL plus 10 s for propagation) after that write, so nobody is sent to an old cached address; joins meanwhile get `starting`
with the remaining wait as `retry_after_s`. Worker secret `CF_DNS_TOKEN` is a Cloudflare API token with DNS edit
on that zone only; var `CF_ZONE_ID` is the zone id. The Worker refuses to write any other name.
