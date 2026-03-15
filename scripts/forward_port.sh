#!/bin/bash

# Config
REGION="ap-northeast-1"
LOCAL_PORT=15432
REMOTE_PORT=5432
DB_ENDPOINT="pic-kabu-dev-postgres.cnmyuwsqiq8y.ap-northeast-1.rds.amazonaws.com"
TAG_KEY="Environment"
TAG_VALUE="dev"
AWS_PROFILE="default"

# Step 1: List instances
echo "Listing running instances with tag $TAG_KEY=$TAG_VALUE..."
INSTANCES=$(aws ec2 describe-instances \
    --region $REGION \
    --filters "Name=tag:$TAG_KEY,Values=$TAG_VALUE" "Name=instance-state-name,Values=running" \
    --query "Reservations[].Instances[].[InstanceId,PrivateIpAddress]" \
    --output text \
    --profile "$AWS_PROFILE")

if [ -z "$INSTANCES" ]; then
    echo "No running instances found."
    exit 1
fi

# Display instances
echo "$INSTANCES" | nl -w2 -s'. '

# Select instance
read -p "Select instance number to use for port forwarding: " CHOICE
INSTANCE_ID=$(echo "$INSTANCES" | sed -n "${CHOICE}p" | awk '{print $1}')

if [ -z "$INSTANCE_ID" ]; then
    echo "Invalid choice."
    exit 1
fi

echo "Starting port forwarding to DB $DB_ENDPOINT through instance $INSTANCE_ID..."
aws ssm start-session \
    --profile "$AWS_PROFILE" \
    --region $REGION \
    --target "$INSTANCE_ID" \
    --document-name "AWS-StartPortForwardingSessionToRemoteHost" \
    --parameters "host=$DB_ENDPOINT,portNumber=$REMOTE_PORT,localPortNumber=$LOCAL_PORT"
