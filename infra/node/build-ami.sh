#!/bin/bash
# Bakes the Connect node AMI (infra/node/README.md). Owner yes required: this creates AWS resources.
#
#   infra/node/build-ami.sh --dry-run [options]   prints every AWS call; calls nothing
#   infra/node/build-ami.sh --yes [options]       does it
#
# Options: --region us-east-1   --ref <git commit, default HEAD; must be pushed to GitHub>
#          --subnet <subnet-id, default: a default subnet of the default VPC>
#          --builder-type c7i.xlarge
#
# What it does:
#   1. Latest Amazon Linux 2023 x86_64 AMI from the public SSM parameter.
#   2. A builder security group with no inbound rules (tag corevideo-connect=builder).
#   3. A builder instance (tag corevideo-connect=builder; IMDSv2 only; no key pair, no instance
#      profile, so nothing can log in) whose user data clones the public repository at --ref,
#      builds the connect-server image (infra/node/Dockerfile) and Caddy with layer4
#      (infra/node/caddy/Dockerfile), pulls coturn by digest (infra/node/images.env), installs Docker, the units and scripts, cleans up and powers off.
#      Success or failure is written to the serial console (CONNECT-AMI-BUILD-OK/FAILED <ref>).
#   4. create-image from the stopped builder (tags corevideo-connect=node, corevideo-connect-ref),
#      then the builder and its security group are deleted. On any failure the builder is
#      terminated (no stray cost).
#
# Credentials: the operator's own AWS CLI profile (AWS_PROFILE), never the Worker's Connect-only
# IAM user (that key can only run the launch template). Prints the AMI id for launch-template.sh.

set -euo pipefail
# Git Bash (MSYS) rewrites arguments that look like POSIX paths (/aws/service/..., /dev/xvda) into
# Windows paths before the aws CLI sees them; turn that off for every command this script runs.
export MSYS_NO_PATHCONV=1
export MSYS2_ARG_CONV_EXCL='*'
# The aws CLI (Python) on Windows writes with the console code page and crashes on any character
# outside it (the builder's serial console has arrows and box drawing): make it UTF-8.
export PYTHONUTF8=1
export PYTHONIOENCODING=utf-8

# Windows-style paths under Git Bash (pwd -W): with path conversion off, Windows programs (git, the
# aws CLI) must be handed D:/... paths, never /d/....
here=$(cd "$(dirname "$0")" && { pwd -W 2>/dev/null || pwd; })
repo=$(cd "$here/../.." && { pwd -W 2>/dev/null || pwd; })
# shellcheck source=images.env
. "$here/images.env"

MODE=""
REGION=us-east-1
REF=""
SUBNET=""
BUILDER_TYPE=c7i.xlarge
VOLUME_GB=16
REPO_URL=https://github.com/iamfatness/CoreVideo-Connect.git
PARAM=/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64

usage() {
	sed -n '2,12p' "$0" >&2
	exit 2
}
while [[ $# -gt 0 ]]; do
	case "$1" in
	--dry-run) [[ -z "$MODE" ]] || usage; MODE=dry ;;
	--yes) [[ -z "$MODE" ]] || usage; MODE=yes ;;
	--region) REGION=${2:?}; shift ;;
	--ref) REF=${2:?}; shift ;;
	--subnet) SUBNET=${2:?}; shift ;;
	--builder-type) BUILDER_TYPE=${2:?}; shift ;;
	*) usage ;;
	esac
	shift
done
[[ -n "$MODE" ]] || {
	echo "refusing to run without --dry-run or --yes (this creates AWS resources; owner yes first)" >&2
	usage
}

# ---- printing and running ----

exec 3>&1
say() {
	printf '+ aws' >&3
	printf ' %q' "$@" >&3
	printf '\n' >&3
}
# A call whose output is not needed.
aws_do() {
	say "$@"
	if [[ "$MODE" == yes ]]; then aws --region "$REGION" "$@" >/dev/null; fi
}
# A call whose output (text) is needed: in --dry-run the placeholder stands in.
aws_get() {
	local placeholder=$1
	shift
	say "$@"
	if [[ "$MODE" == yes ]]; then aws --region "$REGION" --output text "$@"; else echo "$placeholder"; fi
}

# ---- the commit ----

REF=${REF:-$(git -C "$repo" rev-parse HEAD)}
REF=$(git -C "$repo" rev-parse --verify "$REF^{commit}")
if [[ -z "$(git -C "$repo" branch -r --contains "$REF" 2>/dev/null)" ]]; then
	echo "commit $REF is not on any remote branch: push it first (the builder clones GitHub)" >&2
	[[ "$MODE" == yes ]] && exit 1
fi
SHORT=${REF:0:7}
STAMP=$(date -u +%Y%m%d-%H%M)
NAME="corevideo-connect-node-$SHORT-$STAMP"

# ---- builder user data ----

scratch="$repo/target/node-ami"
mkdir -p "$scratch"
userdata="$scratch/builder-user-data.sh"
sed -e "s|@REF@|$REF|g" -e "s|@REPO_URL@|$REPO_URL|g" \
	-e "s|@COTURN_IMAGE@|$COTURN_IMAGE|g" \
	"$here/builder-user-data.sh" >"$userdata"
if grep -q '@[A-Z_]*@' "$userdata"; then
	echo "builder user data has unfilled values" >&2
	exit 1
fi
# The path as the aws CLI sees it (a Windows CLI under Git Bash needs D:/...).
userdata_cli=$userdata
if command -v cygpath >/dev/null; then userdata_cli=$(cygpath -m "$userdata"); fi
echo "# builder user data: $userdata_cli (ref $REF, $(wc -c <"$userdata") bytes; EC2 allows 16 KB)"

if [[ "$MODE" == yes ]]; then
	command -v aws >/dev/null || {
		echo "aws CLI not found" >&2
		exit 1
	}
fi

BUILDER=""
SG=""
AMI=""
# Terminates the builder, waits until it is gone, then deletes its security group (a group still
# attached to an instance cannot be deleted). Used on success and on failure.
remove_builder() {
	if [[ -n "$BUILDER" ]]; then
		aws --region "$REGION" ec2 terminate-instances --instance-ids "$BUILDER" >/dev/null || true
		aws --region "$REGION" ec2 wait instance-terminated --instance-ids "$BUILDER" ||
			aws --region "$REGION" ec2 wait instance-terminated --instance-ids "$BUILDER" || true
		BUILDER=""
	fi
	if [[ -n "$SG" ]]; then
		local i
		for i in 1 2 3 4 5 6; do
			if aws --region "$REGION" ec2 delete-security-group --group-id "$SG" >/dev/null 2>&1; then
				SG=""
				return 0
			fi
			sleep 10
		done
		echo "could not delete security group $SG; delete it with:" >&2
		echo "  aws --region $REGION ec2 delete-security-group --group-id $SG" >&2
	fi
}
cleanup() {
	local rc=$?
	if [[ "$MODE" == yes && $rc -ne 0 ]]; then
		[[ -n "$BUILDER" ]] && echo "failed: terminating builder $BUILDER" >&2
		remove_builder
		if [[ -n "$AMI" ]]; then
			local snaps
			snaps=$(aws --region "$REGION" --output text ec2 describe-images --image-ids "$AMI" \
				--query 'Images[0].BlockDeviceMappings[].Ebs.SnapshotId' 2>/dev/null || echo "?")
			echo "these remain and are billed: AMI $AMI, snapshot(s) $snaps. To remove them:" >&2
			echo "  aws --region $REGION ec2 deregister-image --image-id $AMI" >&2
			for s in $snaps; do
				echo "  aws --region $REGION ec2 delete-snapshot --snapshot-id $s" >&2
			done
		fi
	fi
}
trap cleanup EXIT

# 1. Base AMI.
BASE=$(aws_get ami-AL2023-LATEST ssm get-parameter --name "$PARAM" --query Parameter.Value)

# 2. Network: the default VPC and one of its default subnets unless --subnet.
if [[ -n "$SUBNET" ]]; then
	VPC=$(aws_get vpc-OF-SUBNET ec2 describe-subnets --subnet-ids "$SUBNET" --query 'Subnets[0].VpcId')
else
	VPC=$(aws_get vpc-DEFAULT ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId')
	SUBNET=$(aws_get subnet-DEFAULT ec2 describe-subnets \
		--filters "Name=vpc-id,Values=$VPC" Name=default-for-az,Values=true --query 'Subnets[0].SubnetId')
fi
[[ "$VPC" != None && "$SUBNET" != None ]] || {
	echo "no default VPC/subnet: pass --subnet" >&2
	exit 1
}

# 3. Builder security group: no inbound rules at all (the default egress lets it fetch).
SG=$(aws_get sg-BUILDER ec2 create-security-group --group-name "corevideo-connect-builder-$SHORT-$STAMP" \
	--description "CoreVideo Connect AMI builder (no inbound)" --vpc-id "$VPC" \
	--tag-specifications 'ResourceType=security-group,Tags=[{Key=corevideo-connect,Value=builder}]' \
	--query GroupId)

# 4. Builder.
BUILDER=$(aws_get i-BUILDER ec2 run-instances --image-id "$BASE" --instance-type "$BUILDER_TYPE" \
	--count 1 --subnet-id "$SUBNET" --security-group-ids "$SG" --associate-public-ip-address \
	--instance-initiated-shutdown-behavior stop \
	--metadata-options HttpTokens=required,HttpEndpoint=enabled,HttpPutResponseHopLimit=1 \
	--block-device-mappings "DeviceName=/dev/xvda,Ebs={VolumeSize=$VOLUME_GB,VolumeType=gp3,Encrypted=true,DeleteOnTermination=true}" \
	--user-data "file://$userdata_cli" \
	--tag-specifications \
	"ResourceType=instance,Tags=[{Key=corevideo-connect,Value=builder},{Key=Name,Value=$NAME-builder}]" \
	'ResourceType=volume,Tags=[{Key=corevideo-connect,Value=builder}]' \
	--query 'Instances[0].InstanceId')
echo "# builder $BUILDER: building (about 15-25 minutes), then it powers itself off"

# 5. Wait for the builder to stop itself (up to 60 minutes), then read its verdict. Polled, not
# `aws ec2 wait instance-stopped`: that waiter treats `pending` (a fresh instance) as a terminal
# failure.
POLL_S=${CONNECT_POLL_S:-30}
say ec2 describe-instances --instance-ids "$BUILDER" --query 'Reservations[0].Instances[0].State.Name' \
	"# every ${POLL_S} s until stopped, up to 60 min"
if [[ "$MODE" == yes ]]; then
	deadline=$((SECONDS + 3600))
	state=""
	while :; do
		state=$(aws --region "$REGION" --output text ec2 describe-instances --instance-ids "$BUILDER" \
			--query 'Reservations[0].Instances[0].State.Name' || echo unknown)
		state=$(tr -d '[:space:]' <<<"$state")
		case "$state" in
		stopped) break ;;
		pending | running | stopping | unknown) ;;
		*)
			echo "builder is $state, not building" >&2
			exit 1
			;;
		esac
		if ((SECONDS >= deadline)); then
			echo "builder did not stop within 60 minutes (state $state)" >&2
			exit 1
		fi
		sleep "$POLL_S"
	done
	echo "# builder stopped"
fi
say ec2 get-console-output --instance-id "$BUILDER" --latest --query Output '# until it shows the verdict'
if [[ "$MODE" == yes ]]; then
	verdict=""
	for _ in $(seq 1 30); do
		out=$(aws --region "$REGION" --output text ec2 get-console-output --instance-id "$BUILDER" --latest --query Output || true)
		# Byte-wise and as text (-a): any other bytes on the console never hide the verdict.
		if LC_ALL=C grep -aqF "CONNECT-AMI-BUILD-OK $REF" <<<"$out"; then
			verdict=ok
			break
		fi
		if LC_ALL=C grep -aqF "CONNECT-AMI-BUILD-FAILED" <<<"$out"; then
			verdict=failed
			break
		fi
		sleep 10
	done
	if [[ "$verdict" != ok ]]; then
		echo "builder reported ${verdict:-nothing}; last console lines:" >&2
		LC_ALL=C tail -40 <<<"${out:-}" >&2
		exit 1
	fi
fi

# 6. Image.
AMI=$(aws_get ami-NEW ec2 create-image --instance-id "$BUILDER" --name "$NAME" \
	--description "CoreVideo Connect mixer node, commit $REF" \
	--tag-specifications \
	"ResourceType=image,Tags=[{Key=corevideo-connect,Value=node},{Key=corevideo-connect-ref,Value=$REF}]" \
	"ResourceType=snapshot,Tags=[{Key=corevideo-connect,Value=node},{Key=corevideo-connect-ref,Value=$REF}]" \
	--query ImageId)
say ec2 wait image-available --image-ids "$AMI"
say ec2 describe-images --image-ids "$AMI" --query 'Images[0].State' '# must be available'
if [[ "$MODE" == yes ]]; then
	for _ in $(seq 1 4); do
		aws --region "$REGION" ec2 wait image-available --image-ids "$AMI" && break
	done
	state=$(aws --region "$REGION" --output text ec2 describe-images --image-ids "$AMI" --query 'Images[0].State')
	if [[ "$state" != available ]]; then
		echo "AMI $AMI is $state, not available; removing the builder, keeping the image for inspection" >&2
		exit 1
	fi
fi

# 7. Builder and its security group go (terminate, wait until terminated, then the group).
say ec2 terminate-instances --instance-ids "$BUILDER"
say ec2 wait instance-terminated --instance-ids "$BUILDER"
say ec2 delete-security-group --group-id "$SG"
if [[ "$MODE" == yes ]]; then remove_builder; fi

echo
echo "AMI $AMI ($NAME, commit $REF)"
echo "next: infra/node/launch-template.sh --dry-run --ami $AMI"
