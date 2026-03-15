use aws_config::BehaviorVersion;
use aws_config::SdkConfig;
use aws_credential_types::provider::ProvideCredentials;
use aws_credential_types::Credentials;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::SystemTime;
use tracing::{debug, warn};

use crate::error::AppError;
use crate::types::CredentialStatus;

/// List all profile names from ~/.aws/config and ~/.aws/credentials.
pub async fn list_profiles() -> Vec<String> {
    let mut profiles = BTreeSet::new();

    // Parse ~/.aws/config for [profile X] sections and [default]
    if let Some(config_path) = aws_config_path() {
        if let Ok(contents) = tokio::fs::read_to_string(&config_path).await {
            for line in contents.lines() {
                let trimmed = line.trim();
                if let Some(name) = trimmed.strip_prefix("[profile ") {
                    if let Some(name) = name.strip_suffix(']') {
                        profiles.insert(name.trim().to_string());
                    }
                } else if trimmed == "[default]" {
                    profiles.insert("default".to_string());
                }
            }
        }
    }

    // Parse ~/.aws/credentials for [X] sections
    if let Some(creds_path) = aws_credentials_path() {
        if let Ok(contents) = tokio::fs::read_to_string(&creds_path).await {
            for line in contents.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    let name = &trimmed[1..trimmed.len() - 1];
                    profiles.insert(name.trim().to_string());
                }
            }
        }
    }

    debug!(count = profiles.len(), "Discovered AWS profiles");
    profiles.into_iter().collect()
}

/// Load the full AWS SDK config for a given profile name.
pub async fn load_config(profile_name: &str) -> Result<SdkConfig, AppError> {
    let config = aws_config::defaults(BehaviorVersion::latest())
        .profile_name(profile_name)
        .load()
        .await;
    Ok(config)
}

/// Check if the current credentials are still valid.
pub async fn check_credential_status(config: &SdkConfig) -> CredentialStatus {
    let Some(provider) = config.credentials_provider() else {
        return CredentialStatus::Unknown;
    };

    let result: Result<Credentials, _> = provider.provide_credentials().await;
    match result {
        Ok(creds) => {
            if let Some(expiry) = creds.expiry() {
                let now = SystemTime::now();
                let remaining: Result<std::time::Duration, _> = expiry.duration_since(now);
                match remaining {
                    Ok(dur) => {
                        let minutes = (dur.as_secs() / 60) as u32;
                        if minutes < 15 {
                            CredentialStatus::ExpiringSoon {
                                minutes_remaining: minutes,
                            }
                        } else {
                            CredentialStatus::Valid
                        }
                    }
                    Err(_) => CredentialStatus::Expired,
                }
            } else {
                // No expiry means long-lived credentials
                CredentialStatus::Valid
            }
        }
        Err(e) => {
            warn!(error = %e, "Failed to resolve credentials");
            CredentialStatus::Expired
        }
    }
}

fn aws_config_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("AWS_CONFIG_FILE") {
        return Some(PathBuf::from(path));
    }
    dirs::home_dir().map(|h| h.join(".aws").join("config"))
}

fn aws_credentials_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("AWS_SHARED_CREDENTIALS_FILE") {
        return Some(PathBuf::from(path));
    }
    dirs::home_dir().map(|h| h.join(".aws").join("credentials"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;
    use tempfile::NamedTempFile;

    // Mutex to serialize tests that use env vars for AWS config paths.
    // Env vars are process-global, so parallel tests would interfere.
    static ENV_MUTEX: Mutex<()> = Mutex::new(());

    fn write_temp_config(content: &str) -> NamedTempFile {
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(content.as_bytes()).unwrap();
        f.flush().unwrap();
        f
    }

    /// Helper: set env vars, call list_profiles, clean up, return results.
    async fn list_profiles_with_files(config_content: &str, creds_content: &str) -> Vec<String> {
        let _lock = ENV_MUTEX.lock().unwrap();

        let config_file = write_temp_config(config_content);
        let creds_file = write_temp_config(creds_content);

        std::env::set_var("AWS_CONFIG_FILE", config_file.path());
        std::env::set_var("AWS_SHARED_CREDENTIALS_FILE", creds_file.path());

        let profiles = list_profiles().await;

        std::env::remove_var("AWS_CONFIG_FILE");
        std::env::remove_var("AWS_SHARED_CREDENTIALS_FILE");

        profiles
    }

    #[tokio::test]
    async fn list_profiles_parses_config_file() {
        let profiles = list_profiles_with_files(
            "\
[default]
region = us-east-1

[profile staging]
region = us-west-2

[profile production]
region = eu-west-1
",
            "",
        )
        .await;

        assert!(profiles.contains(&"default".to_string()));
        assert!(profiles.contains(&"staging".to_string()));
        assert!(profiles.contains(&"production".to_string()));
        assert_eq!(profiles.len(), 3);
    }

    #[tokio::test]
    async fn list_profiles_parses_credentials_file() {
        let profiles = list_profiles_with_files(
            "",
            "\
[default]
aws_access_key_id = AKIA...
aws_secret_access_key = secret

[dev]
aws_access_key_id = AKIA...
aws_secret_access_key = secret
",
        )
        .await;

        assert!(profiles.contains(&"default".to_string()));
        assert!(profiles.contains(&"dev".to_string()));
        assert_eq!(profiles.len(), 2);
    }

    #[tokio::test]
    async fn list_profiles_merges_config_and_credentials() {
        let profiles = list_profiles_with_files(
            "\
[default]
region = us-east-1

[profile staging]
region = us-west-2
",
            "\
[default]
aws_access_key_id = AKIA...

[production]
aws_access_key_id = AKIA...
",
        )
        .await;

        assert!(profiles.contains(&"default".to_string()));
        assert!(profiles.contains(&"staging".to_string()));
        assert!(profiles.contains(&"production".to_string()));
        assert_eq!(profiles.len(), 3);
    }

    #[tokio::test]
    async fn list_profiles_returns_sorted() {
        let profiles = list_profiles_with_files(
            "\
[profile zebra]
region = us-east-1

[profile alpha]
region = us-west-2

[default]
region = eu-west-1
",
            "",
        )
        .await;

        assert_eq!(profiles, vec!["alpha", "default", "zebra"]);
    }

    #[tokio::test]
    async fn list_profiles_empty_files() {
        let profiles = list_profiles_with_files("", "").await;
        assert!(profiles.is_empty());
    }

    #[tokio::test]
    async fn list_profiles_handles_whitespace_in_profile_names() {
        let profiles = list_profiles_with_files(
            "\
[profile  spaced-name  ]
region = us-east-1
",
            "",
        )
        .await;

        assert!(profiles.contains(&"spaced-name".to_string()));
    }

    #[tokio::test]
    async fn list_profiles_ignores_non_profile_sections() {
        let profiles = list_profiles_with_files(
            "\
[default]
region = us-east-1

[sso-session my-sso]
sso_start_url = https://example.com

[profile real]
region = us-west-2
",
            "",
        )
        .await;

        assert_eq!(profiles.len(), 2);
        assert!(profiles.contains(&"default".to_string()));
        assert!(profiles.contains(&"real".to_string()));
    }

    #[tokio::test]
    async fn list_profiles_nonexistent_files() {
        let _lock = ENV_MUTEX.lock().unwrap();

        std::env::set_var("AWS_CONFIG_FILE", "/tmp/nonexistent_aws_config_test_12345");
        std::env::set_var(
            "AWS_SHARED_CREDENTIALS_FILE",
            "/tmp/nonexistent_aws_creds_test_12345",
        );

        let profiles = list_profiles().await;

        std::env::remove_var("AWS_CONFIG_FILE");
        std::env::remove_var("AWS_SHARED_CREDENTIALS_FILE");

        assert!(profiles.is_empty());
    }

    #[test]
    fn aws_config_path_uses_env_var() {
        let _lock = ENV_MUTEX.lock().unwrap();

        std::env::set_var("AWS_CONFIG_FILE", "/custom/path/config");
        let path = aws_config_path();
        std::env::remove_var("AWS_CONFIG_FILE");
        assert_eq!(path, Some(PathBuf::from("/custom/path/config")));
    }

    #[test]
    fn aws_credentials_path_uses_env_var() {
        let _lock = ENV_MUTEX.lock().unwrap();

        std::env::set_var("AWS_SHARED_CREDENTIALS_FILE", "/custom/path/credentials");
        let path = aws_credentials_path();
        std::env::remove_var("AWS_SHARED_CREDENTIALS_FILE");
        assert_eq!(path, Some(PathBuf::from("/custom/path/credentials")));
    }
}
