use aws_sdk_rds::Client as RdsClient;
use tracing::debug;

use crate::error::AppError;
use crate::types::DatabaseInfo;

/// List all RDS instances and Aurora clusters with their endpoints.
pub async fn list_databases(rds_client: &RdsClient) -> Result<Vec<DatabaseInfo>, AppError> {
    let mut databases = Vec::new();

    // List RDS instances
    let mut next_marker: Option<String> = None;
    loop {
        let mut req = rds_client.describe_db_instances();
        if let Some(marker) = next_marker.take() {
            req = req.marker(marker);
        }

        let resp = req.send().await.map_err(|e| AppError::AwsSdk {
            message: format!("DescribeDBInstances failed: {}", e),
            retryable: true,
        })?;

        for db in resp.db_instances() {
            let identifier = db.db_instance_identifier().unwrap_or_default().to_string();
            let engine = db.engine().unwrap_or("unknown").to_string();
            let port = db.endpoint().and_then(|ep| ep.port()).unwrap_or(0) as u16;
            let endpoint = db
                .endpoint()
                .and_then(|ep| ep.address())
                .unwrap_or_default()
                .to_string();

            // Skip instances without endpoints (e.g., still creating)
            if endpoint.is_empty() || port == 0 {
                continue;
            }

            databases.push(DatabaseInfo {
                identifier,
                engine,
                endpoint,
                port,
            });
        }

        next_marker = resp.marker().map(|s| s.to_string());
        if next_marker.is_none() {
            break;
        }
    }

    // List Aurora clusters (reader/writer endpoints)
    let mut next_marker: Option<String> = None;
    loop {
        let mut req = rds_client.describe_db_clusters();
        if let Some(marker) = next_marker.take() {
            req = req.marker(marker);
        }

        let resp = req.send().await.map_err(|e| AppError::AwsSdk {
            message: format!("DescribeDBClusters failed: {}", e),
            retryable: true,
        })?;

        for cluster in resp.db_clusters() {
            let identifier = cluster
                .db_cluster_identifier()
                .unwrap_or_default()
                .to_string();
            let engine = cluster.engine().unwrap_or("aurora").to_string();
            let port = cluster.port().unwrap_or(0) as u16;

            // Writer endpoint
            if let Some(ep) = cluster.endpoint() {
                if !ep.is_empty() && port > 0 {
                    databases.push(DatabaseInfo {
                        identifier: format!("{} (writer)", identifier),
                        engine: engine.clone(),
                        endpoint: ep.to_string(),
                        port,
                    });
                }
            }

            // Reader endpoint
            if let Some(ep) = cluster.reader_endpoint() {
                if !ep.is_empty() && port > 0 {
                    databases.push(DatabaseInfo {
                        identifier: format!("{} (reader)", identifier),
                        engine: engine.clone(),
                        endpoint: ep.to_string(),
                        port,
                    });
                }
            }
        }

        next_marker = resp.marker().map(|s| s.to_string());
        if next_marker.is_none() {
            break;
        }
    }

    // Sort by identifier
    databases.sort_by(|a, b| a.identifier.to_lowercase().cmp(&b.identifier.to_lowercase()));

    // Deduplicate: Aurora cluster endpoints may overlap with instance endpoints.
    // Keep the first occurrence (cluster-level entry is more descriptive).
    databases.dedup_by(|a, b| a.endpoint == b.endpoint);

    debug!(count = databases.len(), "Discovered RDS databases");
    Ok(databases)
}
