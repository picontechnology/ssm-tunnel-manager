use aws_sdk_ssm::Client as SsmClient;
use tracing::{debug, info};

use crate::error::AppError;

/// Response from StartSession containing everything needed to spawn the plugin.
#[derive(Debug, Clone)]
pub struct SessionResponse {
    pub session_id: String,
    /// JSON-serialized StartSession API response (passed to plugin).
    pub response_json: String,
    /// JSON-serialized StartSession request parameters (passed to plugin).
    pub request_params_json: String,
    /// AWS region.
    pub region: String,
    /// SSM endpoint URL.
    pub endpoint: String,
    /// Profile name used.
    pub profile: String,
}

/// Start a port-forwarding session to a remote host through an SSM-managed instance.
pub async fn start_port_forward_session(
    ssm_client: &SsmClient,
    instance_id: &str,
    remote_host: &str,
    remote_port: u16,
    local_port: u16,
    region: &str,
    profile: &str,
) -> Result<SessionResponse, AppError> {
    let document_name = "AWS-StartPortForwardingSessionToRemoteHost";

    debug!(
        instance_id,
        remote_host,
        remote_port,
        local_port,
        document_name,
        "Starting port-forward session"
    );

    let resp = ssm_client
        .start_session()
        .target(instance_id)
        .document_name(document_name)
        .parameters("host", vec![remote_host.to_string()])
        .parameters("portNumber", vec![remote_port.to_string()])
        .parameters("localPortNumber", vec![local_port.to_string()])
        .send()
        .await
        .map_err(|e| AppError::AwsSdk {
            message: format!("StartSession failed: {}", e),
            retryable: true,
        })?;

    let session_id = resp
        .session_id()
        .ok_or_else(|| AppError::AwsSdk {
            message: "StartSession response missing session_id".to_string(),
            retryable: false,
        })?
        .to_string();

    let stream_url = resp
        .stream_url()
        .ok_or_else(|| AppError::AwsSdk {
            message: "StartSession response missing stream_url".to_string(),
            retryable: false,
        })?
        .to_string();

    let token_value = resp
        .token_value()
        .ok_or_else(|| AppError::AwsSdk {
            message: "StartSession response missing token_value".to_string(),
            retryable: false,
        })?
        .to_string();

    // Build the JSON response that the plugin expects
    let response_json = serde_json::json!({
        "SessionId": session_id,
        "StreamUrl": stream_url,
        "TokenValue": token_value,
    })
    .to_string();

    // Build the request parameters JSON that the plugin expects
    let request_params_json = serde_json::json!({
        "Target": instance_id,
        "DocumentName": document_name,
        "Parameters": {
            "host": [remote_host],
            "portNumber": [remote_port.to_string()],
            "localPortNumber": [local_port.to_string()],
        }
    })
    .to_string();

    let endpoint = format!("https://ssm.{}.amazonaws.com", region);

    info!(
        session_id = %session_id,
        instance_id,
        local_port,
        "SSM session started"
    );

    Ok(SessionResponse {
        session_id,
        response_json,
        request_params_json,
        region: region.to_string(),
        endpoint,
        profile: profile.to_string(),
    })
}

/// Terminate an active SSM session.
pub async fn terminate_session(
    ssm_client: &SsmClient,
    session_id: &str,
) -> Result<(), AppError> {
    debug!(session_id, "Terminating SSM session");

    ssm_client
        .terminate_session()
        .session_id(session_id)
        .send()
        .await
        .map_err(|e| AppError::AwsSdk {
            message: format!("TerminateSession failed: {}", e),
            retryable: false,
        })?;

    info!(session_id, "SSM session terminated");
    Ok(())
}
