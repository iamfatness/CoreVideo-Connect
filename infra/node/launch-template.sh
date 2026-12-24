#!/bin/bash
# Creates the Connect node security group and launch template, or rolls the template to a new AMI
# (infra/node/README.md). Owner yes required: this creates AWS resources.
#
#   infra/node/launch-template.sh --dry-run --ami <ami-id> [options]   prints every AWS call
#   infra/node/launch-template.sh --yes --ami <ami-id> [options]       does it
#
# Options: --region us-east-1   --subnet <subnet-id, default: a default subnet of the default VPC
#          offering c7i.large>
#
# Security group corevideo-connect-node (tag corevideo-connect=node), inbound from anywhere:
#   443/tcp (WSS, and TLS-ALPN-01 for the node certificate), 3478/udp+tcp (TURN), 5349/tcp (TURN
#   over TLS), 40000/udp (media). No SSH and no instance profile, so no Session Manager either:
#   nodes are inspected with `aws ec2 get-console-output --latest` (the journal is on the console).
# Launch template corevideo-connect-node (tag corevideo-connect=node): c7i.large, the AMI, that
#   subnet and group with a public IPv4, 16 GB gp3 root encrypted with the default aws/ebs key, IMDSv2 required (hop limit 1), stop on
#   shutdown; no instance profile and no TagSpecifications (the Worker's IAM policy tags instances
#   at RunInstances only; infra/aws/README.md). An existing template gets a new version with the new
#   AMI, made the default (the Worker launches the default version).
#
# Prints the template id and ARN for infra/aws/iam-policy.json and the Worker var
# AWS_LAUNCH_TEMPLATE_ID. Operator credentials (AWS_PROFILE), never the Worker's key.

set -euo pipefail
# Git Bash (MSYS) rewrites arguments that look like POSIX paths (/aws/service/..., /dev/xvda) into
# Windows paths before the aws CLI sees them; turn that off for every command this script runs.
export MSYS_NO_PATHCONV=1
export MSYS2_ARG_CONV_EXCL='*'
# The aws CLI (Python) on Windows otherwise writes with the console code page and crashes on
# characters outside it.
export PYTHONUTF8=1
export PYTHONIOENCODING=utf-8

MODE=""
REGION=us-east-1
AMI=""
SUBNET=""
TYPE=c7i.large
VOLUME_GB=16
SG_NAME=corevideo-connect-node
LT_NAME=corevideo-connect-node

usage() {
	sed -n '2,10p' "$0" >&2
	exit 2
}
while [[ $# -gt 0 ]]; do
	case "$1" in
	--dry-run) [[ -z "$MODE" ]] || usage; MODE=dry ;;
	--yes) [[ -z "$MODE" ]] || usage; MODE=yes ;;
	--region) REGION=${2:?}; shift ;;
	--ami) AMI=${2:?}; shift ;;
	--subnet) SUBNET=${2:?}; shift ;;
	*) usage ;;
	esac
	shift
done
[[ -n "$MODE" ]] || {
	echo "refusing to run without --dry-run or --yes (this creates AWS resources; owner yes first)" >&2
	usage
}
[[ "$AMI" =~ ^ami-[0-9a-f]{8,17}$ ]] || {
	echo "--ami <ami-id> is required (build-ami.sh prints it)" >&2
	exit 2
}

exec 3>&1
say() {
	printf '+ aws' >&3
	printf ' %q' "$@" >&3
	printf '\n' >&3
}
aws_do() {
	say "$@"
	if [[ "$MODE" == yes ]]; then aws --region "$REGION" "$@" >/dev/null; fi
}
aws_get() {
	local placeholder=$1
	shift
	say "$@"
	if [[ "$MODE" == yes ]]; then aws --region "$REGION" --output text "$@"; else echo "$placeholder"; fi
}
if [[ "$MODE" == yes ]]; then
	command -v aws >/dev/null || {
		echo "aws CLI not found" >&2
		exit 1
	}
fi

ACCOUNT=$(aws_get ACCOUNT_ID sts get-caller-identity --query Account)

# Pre-flight (read-only): the node disks are encrypted with the account's default EBS key, which
# must be the AWS-managed alias/aws/ebs. The Worker's Connect-only IAM user has no KMS permission
# (infra/aws/iam-policy.json); the AWS-managed key's own policy lets EC2 use it for any principal
# of the account, a customer-managed default key does not.
KMS=$(aws_get alias/aws/ebs ec2 get-ebs-default-kms-key-id --query KmsKeyId)
if [[ "$KMS" != alias/aws/ebs ]]; then
	cat >&2 <<EOF
The account's default EBS encryption key is $KMS, not alias/aws/ebs. Launches by the Worker's
Connect-only IAM user would fail. Either reset the default key
  aws ec2 reset-ebs-default-kms-key-id --region $REGION
or grant that user, on key $KMS (key policy or IAM, conditioned on kms:ViaService=ec2.$REGION.amazonaws.com):
  kms:CreateGrant, kms:Decrypt, kms:DescribeKey, kms:GenerateDataKeyWithoutPlaintext, kms:ReEncrypt*
and add them to infra/aws/iam-policy.json (and its test) in the same change.
EOF
	exit 1
fi

# The AMI must be ours.
tag=$(aws_get node ec2 describe-images --image-ids "$AMI" \
	--query "Images[0].Tags[?Key=='corevideo-connect'].Value | [0]")
[[ "$tag" == node ]] || {
	echo "$AMI is not tagged corevideo-connect=node" >&2
	exit 1
}

# Network: the default VPC, and a default subnet whose zone offers the instance type.
if [[ -n "$SUBNET" ]]; then
	VPC=$(aws_get vpc-OF-SUBNET ec2 describe-subnets --subnet-ids "$SUBNET" --query 'Subnets[0].VpcId')
	AZ=$(aws_get us-east-1a ec2 describe-subnets --subnet-ids "$SUBNET" --query 'Subnets[0].AvailabilityZone')
	offered=$(aws_get "$AZ" ec2 describe-instance-type-offerings --location-type availability-zone \
		--filters "Name=instance-type,Values=$TYPE" "Name=location,Values=$AZ" --query 'InstanceTypeOfferings[].Location')
	[[ "$offered" == *"$AZ"* ]] || {
		echo "$TYPE is not offered in $AZ" >&2
		exit 1
	}
else
	VPC=$(aws_get vpc-DEFAULT ec2 describe-vpcs --filters Name=is-default,Values=true --query 'Vpcs[0].VpcId')
	ZONES=$(aws_get us-east-1a ec2 describe-instance-type-offerings --location-type availability-zone \
		--filters "Name=instance-type,Values=$TYPE" --query 'InstanceTypeOfferings[].Location')
	SUBNET=""
	for z in $ZONES; do
		s=$(aws_get subnet-DEFAULT ec2 describe-subnets --filters "Name=vpc-id,Values=$VPC" \
			Name=default-for-az,Values=true "Name=availability-zone,Values=$z" --query 'Subnets[0].SubnetId')
		if [[ -n "$s" && "$s" != None ]]; then
			SUBNET=$s
			break
		fi
	done
	[[ -n "$SUBNET" ]] || {
		echo "no default subnet in a zone offering $TYPE: pass --subnet" >&2
		exit 1
	}
fi

# Security group (created once; its rules are re-applied, duplicates ignored).
SG=$(aws_get None ec2 describe-security-groups \
	--filters "Name=vpc-id,Values=$VPC" "Name=group-name,Values=$SG_NAME" --query 'SecurityGroups[0].GroupId')
if [[ "$SG" == None || -z "$SG" ]]; then
	SG=$(aws_get sg-NODE ec2 create-security-group --group-name "$SG_NAME" \
		--description "CoreVideo Connect mixer nodes: WSS, TURN, media; no SSH" --vpc-id "$VPC" \
		--tag-specifications 'ResourceType=security-group,Tags=[{Key=corevideo-connect,Value=node}]' \
		--query GroupId)
fi
rule() { # rule <proto> <port> <description>
	local perm="IpProtocol=$1,FromPort=$2,ToPort=$2,IpRanges=[{CidrIp=0.0.0.0/0,Description=$3}]"
	say ec2 authorize-security-group-ingress --group-id "$SG" --ip-permissions "$perm"
	if [[ "$MODE" == yes ]]; then
		local err
		if ! err=$(aws --region "$REGION" ec2 authorize-security-group-ingress --group-id "$SG" \
			--ip-permissions "$perm" 2>&1 >/dev/null); then
			grep -q InvalidPermission.Duplicate <<<"$err" || {
				echo "$err" >&2
				exit 1
			}
		fi
	fi
}
rule tcp 443 wss-and-acme
rule udp 3478 turn-udp
rule tcp 3478 turn-tcp
rule tcp 5349 turn-tls
rule udp 40000 media

DATA=$(
	cat <<EOF
{"ImageId":"$AMI","InstanceType":"$TYPE",
 "NetworkInterfaces":[{"DeviceIndex":0,"SubnetId":"$SUBNET","Groups":["$SG"],"AssociatePublicIpAddress":true,"DeleteOnTermination":true}],
 "BlockDeviceMappings":[{"DeviceName":"/dev/xvda","Ebs":{"VolumeSize":$VOLUME_GB,"VolumeType":"gp3","Encrypted":true,"DeleteOnTermination":true}}],
 "MetadataOptions":{"HttpTokens":"required","HttpEndpoint":"enabled","HttpPutResponseHopLimit":1,"InstanceMetadataTags":"disabled"},
 "InstanceInitiatedShutdownBehavior":"stop",
 "Monitoring":{"Enabled":false}}
EOF
)
DATA=$(tr -d '\n' <<<"$DATA")

LT=$(aws_get None ec2 describe-launch-templates --filters "Name=launch-template-name,Values=$LT_NAME" \
	--query 'LaunchTemplates[0].LaunchTemplateId')
if [[ "$LT" == None || -z "$LT" ]]; then
	LT=$(aws_get lt-NEW ec2 create-launch-template --launch-template-name "$LT_NAME" \
		--version-description "$AMI" --launch-template-data "$DATA" \
		--tag-specifications 'ResourceType=launch-template,Tags=[{Key=corevideo-connect,Value=node}]' \
		--query LaunchTemplate.LaunchTemplateId)
	echo "# created launch template $LT"
	if [[ "$MODE" == dry ]]; then
		echo "# (when the template already exists, instead: create-launch-template-version with the same"
		echo "#  --launch-template-data, then modify-launch-template --default-version <new version>)"
	fi
else
	V=$(aws_get 2 ec2 create-launch-template-version --launch-template-id "$LT" \
		--version-description "$AMI" --launch-template-data "$DATA" \
		--query LaunchTemplateVersion.VersionNumber)
	aws_do ec2 modify-launch-template --launch-template-id "$LT" --default-version "$V"
	echo "# launch template $LT: version $V (AMI $AMI) is now the default"
fi

ARN="arn:aws:ec2:$REGION:$ACCOUNT:launch-template/$LT"
cat <<EOF

security group     $SG ($SG_NAME, $VPC)
subnet             $SUBNET
launch template    $LT
launch template ARN $ARN

Substitute into infra/aws/iam-policy.json (ACCOUNT_ID, LAUNCH_TEMPLATE_ID) before attaching it:
  sed -e 's/ACCOUNT_ID/$ACCOUNT/g' -e 's/LAUNCH_TEMPLATE_ID/$LT/g' infra/aws/iam-policy.json
and set the Worker var AWS_LAUNCH_TEMPLATE_ID = "$LT" (services/connect/wrangler.jsonc).
EOF
