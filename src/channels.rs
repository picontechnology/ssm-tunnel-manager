use tokio::sync::mpsc;

use crate::error::AppError;
use crate::types::{CredentialStatus, DatabaseInfo, InstanceInfo, TunnelId, TunnelState};

/// Commands sent from the UI thread to the async backend.
#[derive(Debug)]
pub enum UiCommand {
    /// User selected an AWS profile from the menu.
    SelectProfile(String),

    /// User requested to refresh the instance list.
    RefreshInstances,

    /// User requested to start a tunnel.
    StartTunnel {
        instance_id: String,
        remote_host: String,
        remote_port: u16,
        local_port: u16,
    },

    /// User requested to stop a specific tunnel.
    StopTunnel { tunnel_id: TunnelId },

    /// User requested to stop all tunnels.
    StopAllTunnels,

    /// User requested to stop all tunnels and quit.
    Quit,
}

/// Updates sent from the async backend to the UI thread.
#[derive(Debug)]
pub enum UiUpdate {
    /// Available AWS profiles loaded from config.
    ProfilesLoaded(Vec<String>),

    /// Active profile changed, credential status updated.
    ProfileChanged {
        profile: String,
        status: CredentialStatus,
    },

    /// Instance list refreshed.
    InstancesLoaded(Vec<InstanceInfo>),

    /// RDS database list refreshed.
    DatabasesLoaded(Vec<DatabaseInfo>),

    /// A tunnel's state changed.
    TunnelStateChanged {
        tunnel_id: TunnelId,
        config: Option<crate::types::TunnelConfig>,
        state: TunnelState,
    },

    /// An error occurred that the user should see.
    Error(AppError),

    /// Credential status changed (e.g., expiring soon, expired).
    CredentialStatus(CredentialStatus),
}

/// UI-side channel handles.
pub struct UiHandle {
    pub command_tx: mpsc::UnboundedSender<UiCommand>,
    pub update_rx: mpsc::UnboundedReceiver<UiUpdate>,
}

/// Backend-side channel handles.
pub struct BackendHandle {
    pub command_rx: mpsc::UnboundedReceiver<UiCommand>,
    pub update_tx: mpsc::UnboundedSender<UiUpdate>,
}

/// Convenience struct for creating paired channels.
pub struct Channels;

impl Channels {
    /// Create paired UI and backend channel handles.
    pub fn new() -> (UiHandle, BackendHandle) {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (update_tx, update_rx) = mpsc::unbounded_channel();
        (
            UiHandle {
                command_tx,
                update_rx,
            },
            BackendHandle {
                command_rx,
                update_tx,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CredentialStatus, TunnelId, TunnelState};

    #[test]
    fn channels_new_creates_valid_handles() {
        let (ui, _backend) = Channels::new();
        // Verify we can send a command without error
        ui.command_tx
            .send(UiCommand::RefreshInstances)
            .expect("Send should succeed");
    }

    #[tokio::test]
    async fn command_channel_sends_and_receives() {
        let (ui, mut backend) = Channels::new();

        ui.command_tx
            .send(UiCommand::SelectProfile("test-profile".to_string()))
            .unwrap();
        ui.command_tx.send(UiCommand::RefreshInstances).unwrap();
        ui.command_tx.send(UiCommand::Quit).unwrap();

        let cmd1 = backend.command_rx.recv().await.unwrap();
        assert!(matches!(cmd1, UiCommand::SelectProfile(p) if p == "test-profile"));

        let cmd2 = backend.command_rx.recv().await.unwrap();
        assert!(matches!(cmd2, UiCommand::RefreshInstances));

        let cmd3 = backend.command_rx.recv().await.unwrap();
        assert!(matches!(cmd3, UiCommand::Quit));
    }

    #[tokio::test]
    async fn update_channel_sends_and_receives() {
        let (mut ui, backend) = Channels::new();

        backend
            .update_tx
            .send(UiUpdate::ProfilesLoaded(vec![
                "default".to_string(),
                "staging".to_string(),
            ]))
            .unwrap();

        let update = ui.update_rx.recv().await.unwrap();
        match update {
            UiUpdate::ProfilesLoaded(profiles) => {
                assert_eq!(profiles.len(), 2);
                assert_eq!(profiles[0], "default");
                assert_eq!(profiles[1], "staging");
            }
            _ => panic!("Expected ProfilesLoaded"),
        }
    }

    #[tokio::test]
    async fn update_channel_tunnel_state_changed() {
        let (mut ui, backend) = Channels::new();

        backend
            .update_tx
            .send(UiUpdate::TunnelStateChanged {
                tunnel_id: TunnelId(1),
                config: None,
                state: TunnelState::Connected { pid: 42 },
            })
            .unwrap();

        let update = ui.update_rx.recv().await.unwrap();
        match update {
            UiUpdate::TunnelStateChanged {
                tunnel_id, state, ..
            } => {
                assert_eq!(tunnel_id, TunnelId(1));
                assert_eq!(state, TunnelState::Connected { pid: 42 });
            }
            _ => panic!("Expected TunnelStateChanged"),
        }
    }

    #[tokio::test]
    async fn update_channel_credential_status() {
        let (mut ui, backend) = Channels::new();

        backend
            .update_tx
            .send(UiUpdate::CredentialStatus(CredentialStatus::ExpiringSoon {
                minutes_remaining: 10,
            }))
            .unwrap();

        let update = ui.update_rx.recv().await.unwrap();
        match update {
            UiUpdate::CredentialStatus(status) => {
                assert_eq!(
                    status,
                    CredentialStatus::ExpiringSoon {
                        minutes_remaining: 10
                    }
                );
            }
            _ => panic!("Expected CredentialStatus"),
        }
    }

    #[tokio::test]
    async fn start_tunnel_command_fields() {
        let (ui, mut backend) = Channels::new();

        ui.command_tx
            .send(UiCommand::StartTunnel {
                instance_id: "i-abc123".to_string(),
                remote_host: "db.internal".to_string(),
                remote_port: 5432,
                local_port: 15432,
            })
            .unwrap();

        let cmd = backend.command_rx.recv().await.unwrap();
        match cmd {
            UiCommand::StartTunnel {
                instance_id,
                remote_host,
                remote_port,
                local_port,
            } => {
                assert_eq!(instance_id, "i-abc123");
                assert_eq!(remote_host, "db.internal");
                assert_eq!(remote_port, 5432);
                assert_eq!(local_port, 15432);
            }
            _ => panic!("Expected StartTunnel"),
        }
    }

    #[tokio::test]
    async fn stop_tunnel_command() {
        let (ui, mut backend) = Channels::new();

        ui.command_tx
            .send(UiCommand::StopTunnel {
                tunnel_id: TunnelId(7),
            })
            .unwrap();

        let cmd = backend.command_rx.recv().await.unwrap();
        match cmd {
            UiCommand::StopTunnel { tunnel_id } => {
                assert_eq!(tunnel_id, TunnelId(7));
            }
            _ => panic!("Expected StopTunnel"),
        }
    }

    #[test]
    fn dropping_sender_closes_channel() {
        let (ui, mut backend) = Channels::new();
        drop(ui.command_tx);
        // try_recv should return disconnected
        match backend.command_rx.try_recv() {
            Err(mpsc::error::TryRecvError::Disconnected) => {} // expected
            other => panic!("Expected Disconnected, got {:?}", other),
        }
    }
}
