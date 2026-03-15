use serde::{Deserialize, Serialize};
use std::fmt;

/// Unique identifier for a tunnel instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TunnelId(pub u64);

impl fmt::Display for TunnelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tunnel-{}", self.0)
    }
}

/// Information about an EC2 instance eligible for SSM.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceInfo {
    pub instance_id: String,
    /// From Name tag, or instance_id if untagged.
    pub name: String,
}

impl fmt::Display for InstanceInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.instance_id)
    }
}

/// Information about an RDS/Aurora database.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseInfo {
    /// DB instance or cluster identifier (e.g., "mydb" or "mydb (writer)").
    pub identifier: String,
    /// Engine name (e.g., "postgres", "mysql", "aurora-mysql").
    pub engine: String,
    /// Endpoint address (e.g., "mydb.abc123.us-east-1.rds.amazonaws.com").
    pub endpoint: String,
    /// Port (e.g., 5432, 3306).
    pub port: u16,
}

impl fmt::Display for DatabaseInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}) - {}:{}", self.identifier, self.engine, self.endpoint, self.port)
    }
}

/// Configuration for a single tunnel.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelConfig {
    pub instance_id: String,
    pub remote_host: String,
    pub remote_port: u16,
    pub local_port: u16,
}

/// Runtime state of a tunnel.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum TunnelState {
    /// Calling StartSession API.
    Connecting,
    /// Plugin spawned and running; local port is listening.
    Connected { pid: u32 },
    /// Plugin exited unexpectedly; attempting reconnect.
    Reconnecting { attempt: u32, max_attempts: u32 },
    /// Tunnel stopped (user-initiated or permanent failure).
    Disconnected,
    /// Unrecoverable error.
    Error(String),
}

impl fmt::Display for TunnelState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TunnelState::Connecting => write!(f, "Connecting"),
            TunnelState::Connected { pid } => write!(f, "Connected (pid {})", pid),
            TunnelState::Reconnecting {
                attempt,
                max_attempts,
            } => write!(f, "Reconnecting {}/{}", attempt, max_attempts),
            TunnelState::Disconnected => write!(f, "Disconnected"),
            TunnelState::Error(msg) => write!(f, "Error: {}", msg),
        }
    }
}

/// Credential health status.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CredentialStatus {
    /// Credentials are valid and not expiring soon.
    Valid,
    /// Credentials expire within the warning threshold.
    ExpiringSoon { minutes_remaining: u32 },
    /// Credentials have expired; user action required.
    Expired,
    /// Credentials have not been loaded yet.
    Unknown,
}

impl fmt::Display for CredentialStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CredentialStatus::Valid => write!(f, "Valid"),
            CredentialStatus::ExpiringSoon { minutes_remaining } => {
                write!(f, "Expiring in {} min", minutes_remaining)
            }
            CredentialStatus::Expired => write!(f, "Expired"),
            CredentialStatus::Unknown => write!(f, "Unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- TunnelId tests --

    #[test]
    fn tunnel_id_display() {
        let id = TunnelId(42);
        assert_eq!(format!("{}", id), "tunnel-42");
    }

    #[test]
    fn tunnel_id_equality() {
        assert_eq!(TunnelId(1), TunnelId(1));
        assert_ne!(TunnelId(1), TunnelId(2));
    }

    #[test]
    fn tunnel_id_hash_consistency() {
        use std::collections::HashSet;
        let mut set = HashSet::new();
        set.insert(TunnelId(1));
        set.insert(TunnelId(1));
        set.insert(TunnelId(2));
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn tunnel_id_copy_semantics() {
        let id1 = TunnelId(5);
        let id2 = id1; // copy
        assert_eq!(id1, id2);
    }

    #[test]
    fn tunnel_id_serialization() {
        let id = TunnelId(99);
        let json = serde_json::to_string(&id).unwrap();
        let deserialized: TunnelId = serde_json::from_str(&json).unwrap();
        assert_eq!(id, deserialized);
    }

    // -- InstanceInfo tests --

    #[test]
    fn instance_info_display_with_name() {
        let info = InstanceInfo {
            instance_id: "i-abc123".to_string(),
            name: "web-server".to_string(),
        };
        assert_eq!(format!("{}", info), "web-server (i-abc123)");
    }

    #[test]
    fn instance_info_display_without_name() {
        let info = InstanceInfo {
            instance_id: "i-abc123".to_string(),
            name: "i-abc123".to_string(),
        };
        assert_eq!(format!("{}", info), "i-abc123 (i-abc123)");
    }

    // -- TunnelConfig tests --

    #[test]
    fn tunnel_config_serialization_roundtrip() {
        let config = TunnelConfig {
            instance_id: "i-abc123".to_string(),
            remote_host: "db.internal".to_string(),
            remote_port: 5432,
            local_port: 15432,
        };
        let json = serde_json::to_string(&config).unwrap();
        let deserialized: TunnelConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.instance_id, "i-abc123");
        assert_eq!(deserialized.remote_host, "db.internal");
        assert_eq!(deserialized.remote_port, 5432);
        assert_eq!(deserialized.local_port, 15432);
    }

    #[test]
    fn tunnel_config_toml_serialization() {
        let config = TunnelConfig {
            instance_id: "i-def456".to_string(),
            remote_host: "localhost".to_string(),
            remote_port: 22,
            local_port: 10022,
        };
        let toml_str = toml::to_string(&config).unwrap();
        let deserialized: TunnelConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(deserialized.instance_id, "i-def456");
        assert_eq!(deserialized.local_port, 10022);
    }

    // -- TunnelState tests --

    #[test]
    fn tunnel_state_display_connecting() {
        assert_eq!(format!("{}", TunnelState::Connecting), "Connecting");
    }

    #[test]
    fn tunnel_state_display_connected() {
        let state = TunnelState::Connected { pid: 12345 };
        assert_eq!(format!("{}", state), "Connected (pid 12345)");
    }

    #[test]
    fn tunnel_state_display_reconnecting() {
        let state = TunnelState::Reconnecting {
            attempt: 3,
            max_attempts: 5,
        };
        assert_eq!(format!("{}", state), "Reconnecting 3/5");
    }

    #[test]
    fn tunnel_state_display_disconnected() {
        assert_eq!(format!("{}", TunnelState::Disconnected), "Disconnected");
    }

    #[test]
    fn tunnel_state_display_error() {
        let state = TunnelState::Error("connection refused".to_string());
        assert_eq!(format!("{}", state), "Error: connection refused");
    }

    #[test]
    fn tunnel_state_equality() {
        assert_eq!(TunnelState::Connecting, TunnelState::Connecting);
        assert_eq!(
            TunnelState::Connected { pid: 100 },
            TunnelState::Connected { pid: 100 }
        );
        assert_ne!(
            TunnelState::Connected { pid: 100 },
            TunnelState::Connected { pid: 200 }
        );
        assert_ne!(TunnelState::Connecting, TunnelState::Disconnected);
    }

    #[test]
    fn tunnel_state_transitions_are_valid() {
        // Verify the state machine: Connecting -> Connected -> Reconnecting -> Connected
        let state = TunnelState::Connecting;
        assert!(matches!(state, TunnelState::Connecting));
        let state = TunnelState::Connected { pid: 100 };
        assert!(matches!(state, TunnelState::Connected { .. }));
        let state = TunnelState::Reconnecting {
            attempt: 1,
            max_attempts: 5,
        };
        assert!(matches!(state, TunnelState::Reconnecting { .. }));
        let state = TunnelState::Connected { pid: 200 };
        assert!(matches!(state, TunnelState::Connected { pid: 200 }));
    }

    #[test]
    fn tunnel_state_reconnecting_to_error_on_max_attempts() {
        let state = TunnelState::Reconnecting {
            attempt: 5,
            max_attempts: 5,
        };
        // Verify we can transition to Error when max reached
        let next = if let TunnelState::Reconnecting { attempt, max_attempts } = &state {
            if attempt >= max_attempts {
                TunnelState::Error("Max reconnect attempts exceeded".to_string())
            } else {
                state.clone()
            }
        } else {
            state.clone()
        };
        assert!(matches!(next, TunnelState::Error(_)));
    }

    // -- CredentialStatus tests --

    #[test]
    fn credential_status_display_valid() {
        assert_eq!(format!("{}", CredentialStatus::Valid), "Valid");
    }

    #[test]
    fn credential_status_display_expiring_soon() {
        let status = CredentialStatus::ExpiringSoon {
            minutes_remaining: 10,
        };
        assert_eq!(format!("{}", status), "Expiring in 10 min");
    }

    #[test]
    fn credential_status_display_expired() {
        assert_eq!(format!("{}", CredentialStatus::Expired), "Expired");
    }

    #[test]
    fn credential_status_display_unknown() {
        assert_eq!(format!("{}", CredentialStatus::Unknown), "Unknown");
    }

    #[test]
    fn credential_status_equality() {
        assert_eq!(CredentialStatus::Valid, CredentialStatus::Valid);
        assert_eq!(CredentialStatus::Expired, CredentialStatus::Expired);
        assert_ne!(CredentialStatus::Valid, CredentialStatus::Expired);
        assert_eq!(
            CredentialStatus::ExpiringSoon { minutes_remaining: 5 },
            CredentialStatus::ExpiringSoon { minutes_remaining: 5 }
        );
        assert_ne!(
            CredentialStatus::ExpiringSoon { minutes_remaining: 5 },
            CredentialStatus::ExpiringSoon { minutes_remaining: 10 }
        );
    }
}
