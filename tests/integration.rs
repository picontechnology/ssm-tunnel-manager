//! Integration tests for SSM Tunnel Manager.
//!
//! These tests call production code paths to verify multi-module interactions
//! without requiring real AWS credentials or infrastructure.

use std::io::Write;
use tempfile::NamedTempFile;

/// Helper to create a temp file with given content.
fn write_temp_file(content: &str) -> NamedTempFile {
    let mut f = NamedTempFile::new().unwrap();
    f.write_all(content.as_bytes()).unwrap();
    f.flush().unwrap();
    f
}

/// Test that the production profile parser works end-to-end with both config
/// and credentials files, including SSO sections that should be excluded.
#[tokio::test]
async fn profile_parsing_end_to_end() {
    let config_content = "\
[default]
region = us-east-1
output = json

[profile dev]
region = us-west-2
sso_start_url = https://mycompany.awsapps.com/start
sso_account_id = 123456789012
sso_role_name = DeveloperAccess
sso_region = us-east-1

[profile staging]
region = eu-west-1
role_arn = arn:aws:iam::123456789012:role/staging
source_profile = default

[sso-session my-sso]
sso_start_url = https://mycompany.awsapps.com/start
sso_region = us-east-1
";

    let creds_content = "\
[default]
aws_access_key_id = AKIAIOSFODNN7EXAMPLE
aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY

[ci-deploy]
aws_access_key_id = AKIAI44QH8DHBEXAMPLE
aws_secret_access_key = je7MtGbClwBF/2Zp9Utk/h3yCo8nvbEXAMPLEKEY
";

    let config_file = write_temp_file(config_content);
    let creds_file = write_temp_file(creds_content);

    std::env::set_var("AWS_CONFIG_FILE", config_file.path());
    std::env::set_var("AWS_SHARED_CREDENTIALS_FILE", creds_file.path());

    // Call the production list_profiles function
    let profiles = ssm_tunnel_manager::aws::config::list_profiles().await;

    std::env::remove_var("AWS_CONFIG_FILE");
    std::env::remove_var("AWS_SHARED_CREDENTIALS_FILE");

    // Verify expected profiles
    assert_eq!(profiles.len(), 4); // default, dev, staging, ci-deploy
    assert!(profiles.contains(&"default".to_string()));
    assert!(profiles.contains(&"dev".to_string()));
    assert!(profiles.contains(&"staging".to_string()));
    assert!(profiles.contains(&"ci-deploy".to_string()));

    // sso-session should NOT appear as a profile
    assert!(!profiles.contains(&"my-sso".to_string()));
}

/// Test port availability checking with actual port binding.
#[test]
fn port_check_integration() {
    use std::net::TcpListener;

    // Get a free port
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    // Port should be in use while listener is alive — call the production function
    let result = ssm_tunnel_manager::tunnel::process::check_port_available(port);
    assert!(result.is_err());

    // Drop the listener, port should be free
    drop(listener);
    let result = ssm_tunnel_manager::tunnel::process::check_port_available(port);
    assert!(result.is_ok());
}

/// Test that the production backoff formula produces expected delays.
#[test]
fn backoff_formula_integration() {
    use std::time::Duration;

    // Call the production reconnect_backoff function
    let delays: Vec<u64> = (1..=5)
        .map(|a| ssm_tunnel_manager::tunnel::manager::reconnect_backoff(a).as_secs())
        .collect();
    assert_eq!(delays, vec![2, 4, 8, 16, 30]);

    // Verify cap holds for higher attempts
    assert_eq!(
        ssm_tunnel_manager::tunnel::manager::reconnect_backoff(6),
        Duration::from_secs(30)
    );
    assert_eq!(
        ssm_tunnel_manager::tunnel::manager::reconnect_backoff(100),
        Duration::from_secs(30)
    );
}

/// Test TunnelConfig serialization round-trip using the production type.
#[test]
fn tunnel_config_serialization_roundtrip() {
    use ssm_tunnel_manager::types::TunnelConfig;

    let config = TunnelConfig {
        instance_id: "i-0123456789abcdef".to_string(),
        remote_host: "rds-instance.cluster-abc.us-east-1.rds.amazonaws.com".to_string(),
        remote_port: 5432,
        local_port: 15432,
    };

    // JSON round-trip
    let json = serde_json::to_string_pretty(&config).unwrap();
    let from_json: TunnelConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(config.instance_id, from_json.instance_id);
    assert_eq!(config.remote_host, from_json.remote_host);
    assert_eq!(config.remote_port, from_json.remote_port);
    assert_eq!(config.local_port, from_json.local_port);

    // TOML round-trip
    let toml_str = toml::to_string(&config).unwrap();
    let from_toml: TunnelConfig = toml::from_str(&toml_str).unwrap();
    assert_eq!(config.instance_id, from_toml.instance_id);
    assert_eq!(config.local_port, from_toml.local_port);
}
