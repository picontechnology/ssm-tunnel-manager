use aws_sdk_ec2::Client as Ec2Client;
use aws_sdk_ssm::Client as SsmClient;
use tracing::debug;

use crate::error::AppError;
use crate::types::InstanceInfo;

/// Discover EC2 instances that are eligible for SSM sessions.
/// Filters for running instances, then cross-references with SSM
/// DescribeInstanceInformation to confirm SSM agent is online.
pub async fn list_ssm_eligible_instances(
    ec2_client: &Ec2Client,
    ssm_client: &SsmClient,
) -> Result<Vec<InstanceInfo>, AppError> {
    // First, get all instance IDs that have an online SSM agent
    let ssm_instance_ids = get_ssm_managed_instances(ssm_client).await?;

    if ssm_instance_ids.is_empty() {
        debug!("No SSM-managed instances found");
        return Ok(Vec::new());
    }

    // Then, get EC2 instance details for those instances
    let mut instances = Vec::new();
    let mut next_token: Option<String> = None;

    loop {
        let mut req = ec2_client
            .describe_instances()
            .filters(
                aws_sdk_ec2::types::Filter::builder()
                    .name("instance-state-name")
                    .values("running")
                    .build(),
            );

        // Filter to only SSM-managed instances
        for id in &ssm_instance_ids {
            req = req.instance_ids(id.as_str());
        }

        if let Some(token) = next_token.take() {
            req = req.next_token(token);
        }

        let resp = req.send().await.map_err(|e| AppError::AwsSdk {
            message: format!("DescribeInstances failed: {}", e),
            retryable: true,
        })?;

        for reservation in resp.reservations() {
            for instance in reservation.instances() {
                let instance_id = instance
                    .instance_id()
                    .unwrap_or_default()
                    .to_string();

                let name = instance
                    .tags()
                    .iter()
                    .find(|t| t.key() == Some("Name"))
                    .and_then(|t| t.value())
                    .map(|v: &str| v.to_string())
                    .unwrap_or_else(|| instance_id.clone());

                instances.push(InstanceInfo {
                    instance_id,
                    name,
                });
            }
        }

        next_token = resp.next_token().map(|s| s.to_string());
        if next_token.is_none() {
            break;
        }
    }

    // Sort by name alphabetically
    instances.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

    debug!(count = instances.len(), "Discovered SSM-eligible instances");
    Ok(instances)
}

/// Get instance IDs that have an online SSM agent.
async fn get_ssm_managed_instances(ssm_client: &SsmClient) -> Result<Vec<String>, AppError> {
    let mut instance_ids = Vec::new();
    let mut next_token: Option<String> = None;

    loop {
        let mut req = ssm_client.describe_instance_information().filters(
            aws_sdk_ssm::types::InstanceInformationStringFilter::builder()
                .key("PingStatus")
                .values("Online")
                .build()
                .map_err(|e| AppError::AwsSdk {
                    message: format!("Failed to build SSM filter: {}", e),
                    retryable: false,
                })?,
        );

        if let Some(token) = next_token.take() {
            req = req.next_token(token);
        }

        let resp = req.send().await.map_err(|e| AppError::AwsSdk {
            message: format!("DescribeInstanceInformation failed: {}", e),
            retryable: true,
        })?;

        for info in resp.instance_information_list() {
            if let Some(id) = info.instance_id() {
                instance_ids.push(id.to_string());
            }
        }

        next_token = resp.next_token().map(|s| s.to_string());
        if next_token.is_none() {
            break;
        }
    }

    debug!(
        count = instance_ids.len(),
        "Found SSM-managed online instances"
    );
    Ok(instance_ids)
}
