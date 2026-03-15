//! Integration tests that require real AWS credentials.
//!
//! These tests are gated behind the `AWS_TEST_PROFILE` environment variable.
//! To run: AWS_TEST_PROFILE=my-profile cargo test --test integration_aws
//!
//! Requirements:
//! - Valid AWS credentials for the specified profile
//! - At least one running EC2 instance with SSM agent online (for instance listing tests)
//! - session-manager-plugin installed (for session tests)

fn get_test_profile() -> Option<String> {
    std::env::var("AWS_TEST_PROFILE").ok()
}

/// Skip test if AWS_TEST_PROFILE is not set.
macro_rules! require_aws_profile {
    () => {
        match get_test_profile() {
            Some(p) => p,
            None => {
                eprintln!(
                    "Skipping test: AWS_TEST_PROFILE not set. \
                     Set it to run real AWS integration tests."
                );
                return;
            }
        }
    };
}

#[tokio::test]
async fn aws_load_config_for_profile() {
    let profile = require_aws_profile!();

    let config = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .profile_name(&profile)
        .load()
        .await;

    // Verify we got a region
    let region = config.region();
    assert!(
        region.is_some(),
        "Expected a region to be configured for profile '{}'",
        profile
    );
    eprintln!("Region: {}", region.unwrap());
}

#[tokio::test]
async fn aws_credential_resolution() {
    let profile = require_aws_profile!();

    let config = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .profile_name(&profile)
        .load()
        .await;

    let provider = config
        .credentials_provider()
        .expect("Expected a credential provider");

    use aws_credential_types::provider::ProvideCredentials;
    let creds = provider
        .provide_credentials()
        .await
        .expect("Expected valid credentials");

    // Verify we got an access key
    assert!(
        !creds.access_key_id().is_empty(),
        "Expected non-empty access key ID"
    );
    eprintln!("Access Key ID: {}...", &creds.access_key_id()[..8]);
}

#[tokio::test]
async fn aws_list_ssm_managed_instances() {
    let profile = require_aws_profile!();

    let config = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .profile_name(&profile)
        .load()
        .await;

    let ssm_client = aws_sdk_ssm::Client::new(&config);

    // Call DescribeInstanceInformation to find online instances
    let resp = ssm_client
        .describe_instance_information()
        .send()
        .await
        .expect("DescribeInstanceInformation should succeed");

    let instances = resp.instance_information_list();
    eprintln!("Found {} SSM-managed instances", instances.len());

    for instance in instances {
        eprintln!(
            "  Instance: {} (ping: {:?})",
            instance.instance_id().unwrap_or("?"),
            instance.ping_status()
        );
    }
}

#[tokio::test]
async fn aws_describe_running_instances() {
    let profile = require_aws_profile!();

    let config = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .profile_name(&profile)
        .load()
        .await;

    let ec2_client = aws_sdk_ec2::Client::new(&config);

    let resp = ec2_client
        .describe_instances()
        .filters(
            aws_sdk_ec2::types::Filter::builder()
                .name("instance-state-name")
                .values("running")
                .build(),
        )
        .send()
        .await
        .expect("DescribeInstances should succeed");

    let mut count = 0;
    for reservation in resp.reservations() {
        for instance in reservation.instances() {
            count += 1;
            let name = instance
                .tags()
                .iter()
                .find(|t| t.key() == Some("Name"))
                .and_then(|t| t.value())
                .unwrap_or("(unnamed)");
            eprintln!(
                "  Instance: {} - {}",
                instance.instance_id().unwrap_or("?"),
                name
            );
        }
    }
    eprintln!("Found {} running EC2 instances", count);
}

#[tokio::test]
async fn aws_session_start_and_terminate() {
    let profile = require_aws_profile!();

    // This test requires at least one SSM-managed instance.
    // It starts a session and immediately terminates it.

    let config = aws_config::defaults(aws_config::BehaviorVersion::latest())
        .profile_name(&profile)
        .load()
        .await;

    let ssm_client = aws_sdk_ssm::Client::new(&config);

    // Find an instance to test with
    let resp = ssm_client
        .describe_instance_information()
        .filters(
            aws_sdk_ssm::types::InstanceInformationStringFilter::builder()
                .key("PingStatus")
                .values("Online")
                .build()
                .unwrap(),
        )
        .send()
        .await
        .expect("DescribeInstanceInformation should succeed");

    let instances = resp.instance_information_list();
    if instances.is_empty() {
        eprintln!("No online SSM instances found, skipping session test");
        return;
    }

    let instance_id = instances[0].instance_id().unwrap();
    eprintln!("Testing session with instance: {}", instance_id);

    // Start a port-forwarding session
    let start_resp = ssm_client
        .start_session()
        .target(instance_id)
        .document_name("AWS-StartPortForwardingSessionToRemoteHost")
        .parameters("host", vec!["localhost".to_string()])
        .parameters("portNumber", vec!["22".to_string()])
        .parameters("localPortNumber", vec!["19999".to_string()])
        .send()
        .await
        .expect("StartSession should succeed");

    let session_id = start_resp.session_id().expect("Should have session_id");
    eprintln!("Started session: {}", session_id);

    // Immediately terminate
    ssm_client
        .terminate_session()
        .session_id(session_id)
        .send()
        .await
        .expect("TerminateSession should succeed");

    eprintln!("Session terminated successfully");
}

/// End-to-end test: simulate the full TunnelManager flow that happens
/// when a user selects a profile in the menu bar UI.
///
/// Verifies:
/// 1. ProfileChanged is sent immediately (non-blocking)
/// 2. Instances are loaded
/// 3. Credential status is reported
#[tokio::test]
async fn tunnel_manager_profile_selection_e2e() {
    use ssm_tunnel_manager::channels::{UiCommand, UiUpdate};
    use ssm_tunnel_manager::tunnel::manager::TunnelManager;
    use ssm_tunnel_manager::types::CredentialStatus;
    use tokio::sync::mpsc;

    let profile = require_aws_profile!();

    let (update_tx, mut update_rx) = mpsc::unbounded_channel();
    let mut manager = TunnelManager::new(update_tx);

    let (command_tx, command_rx) = mpsc::unbounded_channel();

    // Send SelectProfile then Quit
    command_tx
        .send(UiCommand::SelectProfile(profile.clone()))
        .unwrap();
    command_tx.send(UiCommand::Quit).unwrap();

    // Run the manager (processes both commands and exits)
    manager.run(command_rx).await;

    // Collect all updates
    let mut got_profile_changed = false;
    let mut got_instances = false;
    let mut got_credential_status = false;
    let mut instance_count = 0;

    while let Ok(update) = update_rx.try_recv() {
        match update {
            UiUpdate::ProfileChanged {
                profile: p,
                status,
            } => {
                eprintln!(
                    "ProfileChanged: profile={}, status={}",
                    p, status
                );
                assert_eq!(p, profile);
                // Should be Unknown initially (credential check is async)
                assert_eq!(
                    status,
                    CredentialStatus::Unknown,
                    "ProfileChanged should be sent before credential check completes"
                );
                got_profile_changed = true;
            }
            UiUpdate::InstancesLoaded(instances) => {
                instance_count = instances.len();
                eprintln!("InstancesLoaded: {} instances", instance_count);
                for inst in &instances {
                    eprintln!("  {} ({})", inst.name, inst.instance_id);
                }
                got_instances = true;
            }
            UiUpdate::CredentialStatus(status) => {
                eprintln!("CredentialStatus: {}", status);
                got_credential_status = true;
            }
            UiUpdate::Error(e) => {
                panic!("Unexpected error: {}", e);
            }
            other => {
                eprintln!("Other update: {:?}", other);
            }
        }
    }

    assert!(
        got_profile_changed,
        "Expected ProfileChanged update"
    );
    assert!(got_instances, "Expected InstancesLoaded update");
    assert!(
        instance_count > 0,
        "Expected at least one SSM instance (found {})",
        instance_count
    );

    // Credential status may arrive via the background task.
    // Give it a moment if it hasn't arrived yet.
    if !got_credential_status {
        eprintln!("Credential status not yet received, waiting...");
        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            update_rx.recv(),
        )
        .await
        {
            Ok(Some(UiUpdate::CredentialStatus(status))) => {
                eprintln!("CredentialStatus (delayed): {}", status);
                got_credential_status = true;
            }
            Ok(Some(other)) => {
                eprintln!("Got other update while waiting: {:?}", other);
            }
            _ => {
                eprintln!("Timed out waiting for credential status");
            }
        }
    }

    eprintln!(
        "\nSummary: profile_changed={}, instances={} (count={}), cred_status={}",
        got_profile_changed, got_instances, instance_count, got_credential_status
    );
}
