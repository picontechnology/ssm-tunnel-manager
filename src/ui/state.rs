use serde::Serialize;
use serde_json;

use crate::channels::UiUpdate;
use crate::types::{CredentialStatus, DatabaseInfo, InstanceInfo, TunnelConfig, TunnelId, TunnelState};

/// A tunnel as rendered in the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelDisplay {
    pub tunnel_id: TunnelId,
    pub label: String,
    pub state: TunnelState,
    pub config: TunnelConfig,
}

/// Holds all the state needed to render the UI.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiState {
    pub profiles: Vec<String>,
    pub active_profile: Option<String>,
    pub credential_status: CredentialStatus,
    pub instances: Vec<InstanceInfo>,
    pub databases: Vec<DatabaseInfo>,
    pub tunnels: Vec<TunnelDisplay>,
    pub loading: bool,
    pub last_error: Option<String>,
}

impl UiState {
    pub fn new() -> Self {
        Self {
            profiles: Vec::new(),
            active_profile: None,
            credential_status: CredentialStatus::Unknown,
            instances: Vec::new(),
            databases: Vec::new(),
            tunnels: Vec::new(),
            loading: false,
            last_error: None,
        }
    }

    /// Serialize the full UI state to JSON for the webview.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    /// Apply a UiUpdate message to the state. Returns true if the UI
    /// needs to be updated.
    pub fn apply_update(&mut self, update: UiUpdate) -> bool {
        match update {
            UiUpdate::ProfilesLoaded(profiles) => {
                self.profiles = profiles;
                true
            }
            UiUpdate::ProfileChanged { profile, status } => {
                self.active_profile = Some(profile);
                self.credential_status = status;
                self.loading = true;
                self.last_error = None;
                true
            }
            UiUpdate::InstancesLoaded(instances) => {
                self.instances = instances;
                self.loading = false;
                true
            }
            UiUpdate::DatabasesLoaded(databases) => {
                self.databases = databases;
                true
            }
            UiUpdate::TunnelStateChanged {
                tunnel_id,
                config,
                state,
            } => {
                if let Some(existing) =
                    self.tunnels.iter_mut().find(|t| t.tunnel_id == tunnel_id)
                {
                    existing.state = state.clone();
                    // Remove disconnected tunnels from the list
                    if state == TunnelState::Disconnected {
                        self.tunnels.retain(|t| t.tunnel_id != tunnel_id);
                    }
                } else if let Some(cfg) = config {
                    // New tunnel
                    let label = format!(
                        "{}:{} -> localhost:{}",
                        cfg.remote_host, cfg.remote_port, cfg.local_port,
                    );
                    self.tunnels.push(TunnelDisplay {
                        tunnel_id,
                        label,
                        state,
                        config: cfg,
                    });
                }
                true
            }
            UiUpdate::Error(err) => {
                self.last_error = Some(err.to_string());
                self.loading = false;
                true
            }
            UiUpdate::CredentialStatus(status) => {
                if self.credential_status != status {
                    self.credential_status = status;
                    true
                } else {
                    false
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AppError;

    fn make_config(local_port: u16) -> TunnelConfig {
        TunnelConfig {
            instance_id: "i-abc123".to_string(),
            remote_host: "db.internal".to_string(),
            remote_port: 5432,
            local_port,
        }
    }

    #[test]
    fn ui_state_initial_values() {
        let state = UiState::new();
        assert!(state.profiles.is_empty());
        assert!(state.active_profile.is_none());
        assert_eq!(state.credential_status, CredentialStatus::Unknown);
        assert!(state.instances.is_empty());
        assert!(state.tunnels.is_empty());
        assert!(!state.loading);
        assert!(state.last_error.is_none());
    }

    #[test]
    fn apply_profiles_loaded() {
        let mut state = UiState::new();
        let changed = state.apply_update(UiUpdate::ProfilesLoaded(vec![
            "default".to_string(),
            "staging".to_string(),
        ]));
        assert!(changed);
        assert_eq!(state.profiles.len(), 2);
        assert_eq!(state.profiles[0], "default");
        assert_eq!(state.profiles[1], "staging");
    }

    #[test]
    fn apply_profile_changed() {
        let mut state = UiState::new();
        state.last_error = Some("old error".to_string());

        let changed = state.apply_update(UiUpdate::ProfileChanged {
            profile: "production".to_string(),
            status: CredentialStatus::Valid,
        });

        assert!(changed);
        assert_eq!(state.active_profile.as_deref(), Some("production"));
        assert_eq!(state.credential_status, CredentialStatus::Valid);
        assert!(state.loading); // loading should be set to true
        assert!(state.last_error.is_none()); // error should be cleared
    }

    #[test]
    fn apply_instances_loaded() {
        let mut state = UiState::new();
        state.loading = true;

        let instances = vec![
            InstanceInfo {
                instance_id: "i-abc".to_string(),
                name: "web".to_string(),
            },
            InstanceInfo {
                instance_id: "i-def".to_string(),
                name: "db".to_string(),
            },
        ];

        let changed = state.apply_update(UiUpdate::InstancesLoaded(instances));
        assert!(changed);
        assert_eq!(state.instances.len(), 2);
        assert!(!state.loading); // loading should be cleared
    }

    #[test]
    fn apply_tunnel_state_new_tunnel() {
        let mut state = UiState::new();
        let config = make_config(5432);

        let changed = state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: Some(config),
            state: TunnelState::Connecting,
        });

        assert!(changed);
        assert_eq!(state.tunnels.len(), 1);
        assert_eq!(state.tunnels[0].tunnel_id, TunnelId(1));
        assert_eq!(state.tunnels[0].state, TunnelState::Connecting);
        assert_eq!(state.tunnels[0].label, "db.internal:5432 -> localhost:5432");
    }

    #[test]
    fn apply_tunnel_state_update_existing() {
        let mut state = UiState::new();
        let config = make_config(5432);

        // Add a tunnel
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: Some(config),
            state: TunnelState::Connecting,
        });

        // Update its state
        let changed = state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Connected { pid: 42 },
        });

        assert!(changed);
        assert_eq!(state.tunnels.len(), 1);
        assert_eq!(state.tunnels[0].state, TunnelState::Connected { pid: 42 });
    }

    #[test]
    fn apply_tunnel_disconnected_removes_tunnel() {
        let mut state = UiState::new();
        let config = make_config(5432);

        // Add a tunnel
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: Some(config),
            state: TunnelState::Connected { pid: 42 },
        });
        assert_eq!(state.tunnels.len(), 1);

        // Disconnect it
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Disconnected,
        });

        assert!(state.tunnels.is_empty());
    }

    #[test]
    fn apply_tunnel_reconnecting() {
        let mut state = UiState::new();
        let config = make_config(5432);

        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: Some(config),
            state: TunnelState::Connected { pid: 42 },
        });

        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Reconnecting {
                attempt: 2,
                max_attempts: 5,
            },
        });

        assert_eq!(state.tunnels.len(), 1);
        assert_eq!(
            state.tunnels[0].state,
            TunnelState::Reconnecting {
                attempt: 2,
                max_attempts: 5
            }
        );
    }

    #[test]
    fn apply_tunnel_error_state() {
        let mut state = UiState::new();
        let config = make_config(5432);

        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: Some(config),
            state: TunnelState::Connected { pid: 42 },
        });

        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Error("max retries exceeded".to_string()),
        });

        assert_eq!(state.tunnels.len(), 1);
        assert!(matches!(state.tunnels[0].state, TunnelState::Error(_)));
    }

    #[test]
    fn apply_error_sets_last_error() {
        let mut state = UiState::new();
        state.loading = true;

        let changed = state.apply_update(UiUpdate::Error(AppError::NoProfileSelected));

        assert!(changed);
        assert_eq!(state.last_error.as_deref(), Some("No AWS profile selected"));
        assert!(!state.loading); // loading should be cleared on error
    }

    #[test]
    fn apply_credential_status() {
        let mut state = UiState::new();

        let changed = state.apply_update(UiUpdate::CredentialStatus(
            CredentialStatus::ExpiringSoon {
                minutes_remaining: 10,
            },
        ));

        assert!(changed);
        assert_eq!(
            state.credential_status,
            CredentialStatus::ExpiringSoon {
                minutes_remaining: 10
            }
        );
    }

    #[test]
    fn apply_credential_status_unchanged_skips_rebuild() {
        let mut state = UiState::new();

        // First update — changes status from Unknown to Valid
        let changed = state.apply_update(UiUpdate::CredentialStatus(CredentialStatus::Valid));
        assert!(changed);

        // Same status again — should NOT trigger a rebuild
        let changed = state.apply_update(UiUpdate::CredentialStatus(CredentialStatus::Valid));
        assert!(!changed);
    }

    #[test]
    fn multiple_tunnels_tracked_independently() {
        let mut state = UiState::new();

        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: Some(make_config(5432)),
            state: TunnelState::Connected { pid: 100 },
        });

        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(2),
            config: Some(make_config(3306)),
            state: TunnelState::Connecting,
        });

        assert_eq!(state.tunnels.len(), 2);

        // Update tunnel 2 to connected
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(2),
            config: None,
            state: TunnelState::Connected { pid: 200 },
        });

        // Disconnect tunnel 1
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Disconnected,
        });

        assert_eq!(state.tunnels.len(), 1);
        assert_eq!(state.tunnels[0].tunnel_id, TunnelId(2));
        assert_eq!(
            state.tunnels[0].state,
            TunnelState::Connected { pid: 200 }
        );
    }

    #[test]
    fn full_lifecycle_simulation() {
        let mut state = UiState::new();

        // 1. Profiles loaded
        state.apply_update(UiUpdate::ProfilesLoaded(vec![
            "default".to_string(),
            "prod".to_string(),
        ]));
        assert_eq!(state.profiles.len(), 2);

        // 2. Profile selected
        state.apply_update(UiUpdate::ProfileChanged {
            profile: "prod".to_string(),
            status: CredentialStatus::Valid,
        });
        assert_eq!(state.active_profile.as_deref(), Some("prod"));
        assert!(state.loading);

        // 3. Instances loaded
        state.apply_update(UiUpdate::InstancesLoaded(vec![InstanceInfo {
            instance_id: "i-abc".to_string(),
            name: "web".to_string(),
        }]));
        assert!(!state.loading);
        assert_eq!(state.instances.len(), 1);

        // 4. Tunnel started
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: Some(make_config(5432)),
            state: TunnelState::Connecting,
        });
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Connected { pid: 42 },
        });
        assert_eq!(state.tunnels.len(), 1);

        // 5. Credential expiring
        state.apply_update(UiUpdate::CredentialStatus(
            CredentialStatus::ExpiringSoon {
                minutes_remaining: 5,
            },
        ));
        assert_eq!(
            state.credential_status,
            CredentialStatus::ExpiringSoon {
                minutes_remaining: 5
            }
        );

        // 6. Tunnel crashes and reconnects
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Reconnecting {
                attempt: 1,
                max_attempts: 5,
            },
        });
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Connected { pid: 43 },
        });

        // 7. Tunnel stopped
        state.apply_update(UiUpdate::TunnelStateChanged {
            tunnel_id: TunnelId(1),
            config: None,
            state: TunnelState::Disconnected,
        });
        assert!(state.tunnels.is_empty());
    }
}
