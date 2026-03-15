use std::collections::HashMap;
use std::time::Duration;

use aws_sdk_ec2::Client as Ec2Client;
use aws_sdk_rds::Client as RdsClient;
use aws_sdk_ssm::Client as SsmClient;
use aws_config::SdkConfig;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};

use crate::aws;
use crate::channels::{UiCommand, UiUpdate};
use crate::error::AppError;
use crate::tunnel::process::{self, TunnelEvent};
use crate::types::{CredentialStatus, TunnelConfig, TunnelId, TunnelState};

const MAX_RECONNECT_ATTEMPTS: u32 = 5;
const READINESS_TIMEOUT_SECS: u64 = 30;

/// Handle to a running tunnel, used for lifecycle management.
struct TunnelHandle {
    config: TunnelConfig,
    state: TunnelState,
    session_id: Option<String>,
    /// PID of the plugin process (stored until Ready event promotes to Connected).
    pid: Option<u32>,
    /// Sender to signal the tunnel's monitoring task to stop.
    cancel_tx: Option<oneshot::Sender<()>>,
    /// JoinHandle for the tunnel's monitoring task.
    _task: Option<JoinHandle<()>>,
}

pub struct TunnelManager {
    update_tx: mpsc::UnboundedSender<UiUpdate>,
    event_tx: mpsc::UnboundedSender<TunnelEvent>,
    event_rx: mpsc::UnboundedReceiver<TunnelEvent>,
    tunnels: HashMap<TunnelId, TunnelHandle>,
    aws_config: Option<SdkConfig>,
    ssm_client: Option<SsmClient>,
    ec2_client: Option<Ec2Client>,
    rds_client: Option<RdsClient>,
    active_profile: Option<String>,
    next_tunnel_id: u64,
    credential_cancel_tx: Option<oneshot::Sender<()>>,
}

impl TunnelManager {
    pub fn new(update_tx: mpsc::UnboundedSender<UiUpdate>) -> Self {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        Self {
            update_tx,
            event_tx,
            event_rx,
            tunnels: HashMap::new(),
            aws_config: None,
            ssm_client: None,
            ec2_client: None,
            rds_client: None,
            active_profile: None,
            next_tunnel_id: 1,
            credential_cancel_tx: None,
        }
    }

    fn next_id(&mut self) -> TunnelId {
        let id = TunnelId(self.next_tunnel_id);
        self.next_tunnel_id += 1;
        id
    }

    /// Main command processing loop.
    pub async fn run(&mut self, mut command_rx: mpsc::UnboundedReceiver<UiCommand>) {
        loop {
            tokio::select! {
                Some(cmd) = command_rx.recv() => {
                    match cmd {
                        UiCommand::SelectProfile(profile) => {
                            self.handle_select_profile(profile).await;
                        }
                        UiCommand::RefreshInstances => {
                            self.handle_refresh_instances().await;
                        }
                        UiCommand::StartTunnel {
                            instance_id,
                            remote_host,
                            remote_port,
                            local_port,
                        } => {
                            self.handle_start_tunnel(
                                instance_id,
                                remote_host,
                                remote_port,
                                local_port,
                            )
                            .await;
                        }
                        UiCommand::StopTunnel { tunnel_id } => {
                            self.handle_stop_tunnel(tunnel_id).await;
                        }
                        UiCommand::StopAllTunnels => {
                            self.handle_stop_all_tunnels().await;
                        }
                        UiCommand::Quit => {
                            self.shutdown_all().await;
                            break;
                        }
                    }
                }
                Some(event) = self.event_rx.recv() => {
                    self.handle_tunnel_event(event).await;
                }
                else => break,
            }
        }
    }

    async fn handle_select_profile(&mut self, profile: String) {
        info!(profile = %profile, "Selecting AWS profile");

        match aws::config::load_config(&profile).await {
            Ok(config) => {
                self.ssm_client = Some(SsmClient::new(&config));
                self.ec2_client = Some(Ec2Client::new(&config));
                self.rds_client = Some(RdsClient::new(&config));

                // Cancel any existing credential monitor
                if let Some(cancel_tx) = self.credential_cancel_tx.take() {
                    let _ = cancel_tx.send(());
                }

                // Spawn credential monitor
                let (cancel_tx, cancel_rx) = oneshot::channel();
                self.credential_cancel_tx = Some(cancel_tx);
                let monitor_config = config.clone();
                let monitor_update_tx = self.update_tx.clone();
                tokio::spawn(credential_monitor(
                    monitor_config,
                    monitor_update_tx,
                    cancel_rx,
                ));

                self.aws_config = Some(config.clone());
                self.active_profile = Some(profile.clone());

                // Send ProfileChanged immediately so the UI shows loading state
                // right away. Credential status is checked asynchronously below
                // to avoid blocking the instance refresh.
                let _ = self.update_tx.send(UiUpdate::ProfileChanged {
                    profile,
                    status: CredentialStatus::Unknown,
                });

                // Refresh instances first (this is what the user is waiting for)
                self.handle_refresh_instances().await;

                // Check credential status in the background (non-blocking)
                let cred_update_tx = self.update_tx.clone();
                tokio::spawn(async move {
                    let status =
                        aws::config::check_credential_status(&config).await;
                    let _ =
                        cred_update_tx.send(UiUpdate::CredentialStatus(status));
                });
            }
            Err(e) => {
                error!(error = %e, "Failed to load AWS profile");
                let _ = self.update_tx.send(UiUpdate::Error(e));
            }
        }
    }

    async fn handle_refresh_instances(&mut self) {
        let (Some(ec2_client), Some(ssm_client)) =
            (self.ec2_client.as_ref(), self.ssm_client.as_ref())
        else {
            let _ = self
                .update_tx
                .send(UiUpdate::Error(AppError::NoProfileSelected));
            return;
        };

        debug!("Refreshing instance list");

        match aws::ec2::list_ssm_eligible_instances(ec2_client, ssm_client).await {
            Ok(instances) => {
                let _ = self.update_tx.send(UiUpdate::InstancesLoaded(instances));
            }
            Err(e) => {
                error!(error = %e, "Failed to list instances");
                let _ = self.update_tx.send(UiUpdate::Error(e));
            }
        }

        // Fetch RDS databases in parallel with instances
        if let Some(rds_client) = self.rds_client.as_ref() {
            match aws::rds::list_databases(rds_client).await {
                Ok(databases) => {
                    let _ = self.update_tx.send(UiUpdate::DatabasesLoaded(databases));
                }
                Err(e) => {
                    // Non-fatal: log but don't block the UI
                    warn!(error = %e, "Failed to list RDS databases");
                }
            }
        }
    }

    async fn handle_start_tunnel(
        &mut self,
        instance_id: String,
        remote_host: String,
        remote_port: u16,
        local_port: u16,
    ) {
        // Check profile first — this is a prerequisite for everything else
        let (Some(ssm_client), Some(profile)) =
            (self.ssm_client.clone(), self.active_profile.clone())
        else {
            let _ = self
                .update_tx
                .send(UiUpdate::Error(AppError::NoProfileSelected));
            return;
        };

        // Then check port availability
        if let Err(e) = process::check_port_available(local_port) {
            let _ = self.update_tx.send(UiUpdate::Error(e));
            return;
        }

        let tunnel_id = self.next_id();
        let config = TunnelConfig {
            instance_id: instance_id.clone(),
            remote_host: remote_host.clone(),
            remote_port,
            local_port,
        };

        // Send Connecting state
        let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
            tunnel_id,
            config: Some(config.clone()),
            state: TunnelState::Connecting,
        });

        let region = self
            .aws_config
            .as_ref()
            .and_then(|c: &SdkConfig| c.region())
            .map(|r| r.as_ref().to_string())
            .unwrap_or_else(|| "us-east-1".to_string());

        match aws::ssm::start_port_forward_session(
            &ssm_client,
            &instance_id,
            &remote_host,
            remote_port,
            local_port,
            &region,
            &profile,
        )
        .await
        {
            Ok(session) => {
                let session_id = session.session_id.clone();

                match process::spawn_plugin(&session) {
                    Ok(child) => {
                        let pid = child.id().unwrap_or(0);

                        let (cancel_tx, cancel_rx) = oneshot::channel();
                        let event_tx = self.event_tx.clone();
                        let task =
                            tokio::spawn(process::monitor_plugin(
                                child,
                                tunnel_id,
                                event_tx,
                                cancel_rx,
                            ));

                        // Spawn readiness timeout
                        let timeout_tx = self.event_tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(READINESS_TIMEOUT_SECS)).await;
                            let _ = timeout_tx.send(TunnelEvent::ReadinessTimeout {
                                tunnel_id,
                            });
                        });

                        // Stay in Connecting until Ready event
                        self.tunnels.insert(
                            tunnel_id,
                            TunnelHandle {
                                config,
                                state: TunnelState::Connecting,
                                session_id: Some(session_id),
                                pid: Some(pid),
                                cancel_tx: Some(cancel_tx),
                                _task: Some(task),
                            },
                        );

                        // Already sent Connecting state above; wait for Ready
                    }
                    Err(e) => {
                        error!(error = %e, "Failed to spawn plugin");
                        // Try to terminate the SSM session since we couldn't use it
                        let _ =
                            aws::ssm::terminate_session(&ssm_client, &session_id)
                                .await;
                        let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
                            tunnel_id,
                            config: None,
                            state: TunnelState::Error(e.to_string()),
                        });
                    }
                }
            }
            Err(e) => {
                error!(error = %e, "Failed to start SSM session");
                let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
                    tunnel_id,
                    config: None,
                    state: TunnelState::Error(e.to_string()),
                });
            }
        }
    }

    async fn handle_stop_tunnel(&mut self, tunnel_id: TunnelId) {
        if let Some(mut handle) = self.tunnels.remove(&tunnel_id) {
            info!(%tunnel_id, "Stopping tunnel");

            // Signal the monitor task to cancel
            if let Some(cancel_tx) = handle.cancel_tx.take() {
                let _ = cancel_tx.send(());
            }

            // Terminate SSM session
            if let (Some(session_id), Some(ssm_client)) =
                (handle.session_id.as_ref(), self.ssm_client.as_ref())
            {
                if let Err(e) =
                    aws::ssm::terminate_session(ssm_client, session_id).await
                {
                    warn!(
                        error = %e,
                        session_id,
                        "Failed to terminate SSM session (may have already expired)"
                    );
                }
            }

            handle.state = TunnelState::Disconnected;
            let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
                tunnel_id,
                config: None,
                state: TunnelState::Disconnected,
            });
        }
    }

    async fn handle_stop_all_tunnels(&mut self) {
        let tunnel_ids: Vec<TunnelId> = self.tunnels.keys().copied().collect();
        for tunnel_id in tunnel_ids {
            self.handle_stop_tunnel(tunnel_id).await;
        }
    }

    async fn handle_tunnel_event(&mut self, event: TunnelEvent) {
        match event {
            TunnelEvent::Ready { tunnel_id } => {
                if let Some(handle) = self.tunnels.get_mut(&tunnel_id) {
                    if matches!(handle.state, TunnelState::Connecting | TunnelState::Reconnecting { .. }) {
                        let pid = handle.pid.unwrap_or(0);
                        let state = TunnelState::Connected { pid };
                        handle.state = state.clone();
                        info!(%tunnel_id, pid, "Tunnel is ready — port is open");
                        let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
                            tunnel_id,
                            config: None,
                            state,
                        });
                    }
                }
            }
            TunnelEvent::ReadinessTimeout { tunnel_id } => {
                let is_still_connecting = self
                    .tunnels
                    .get(&tunnel_id)
                    .map_or(false, |h| matches!(h.state, TunnelState::Connecting));

                if is_still_connecting {
                    warn!(%tunnel_id, "Plugin did not become ready within timeout");
                    if let Some(mut handle) = self.tunnels.remove(&tunnel_id) {
                        if let Some(cancel_tx) = handle.cancel_tx.take() {
                            let _ = cancel_tx.send(());
                        }
                        if let (Some(session_id), Some(ssm_client)) =
                            (handle.session_id.as_ref(), self.ssm_client.as_ref())
                        {
                            let _ =
                                aws::ssm::terminate_session(ssm_client, session_id)
                                    .await;
                        }
                    }
                    let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
                        tunnel_id,
                        config: None,
                        state: TunnelState::Error(
                            "Plugin did not become ready within 30 seconds".to_string(),
                        ),
                    });
                }
            }
            TunnelEvent::Exited { tunnel_id, clean } => {
                // Both clean and non-clean exits trigger reconnect.
                // Clean exit usually means SSM session expired, not user-initiated
                // stop (user stops go through handle_stop_tunnel → cancel_rx).
                if clean {
                    info!(%tunnel_id, "Tunnel exited cleanly (session likely expired), attempting reconnect");
                } else {
                    info!(%tunnel_id, "Tunnel exited unexpectedly, attempting reconnect");
                }
                self.attempt_reconnect(tunnel_id, 1).await;
            }
            TunnelEvent::Crashed {
                tunnel_id,
                code,
                stderr,
            } => {
                warn!(
                    %tunnel_id,
                    code = ?code,
                    %stderr,
                    "Tunnel plugin crashed, attempting reconnect"
                );
                self.attempt_reconnect(tunnel_id, 1).await;
            }
        }
    }

    async fn attempt_reconnect(&mut self, tunnel_id: TunnelId, attempt: u32) {
        if attempt > MAX_RECONNECT_ATTEMPTS {
            error!(%tunnel_id, "Max reconnect attempts exceeded");
            if let Some(handle) = self.tunnels.get_mut(&tunnel_id) {
                handle.state =
                    TunnelState::Error("Max reconnect attempts exceeded".to_string());
            }
            let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
                tunnel_id,
                config: None,
                state: TunnelState::Error(
                    "Max reconnect attempts exceeded".to_string(),
                ),
            });
            return;
        }

        let state = TunnelState::Reconnecting {
            attempt,
            max_attempts: MAX_RECONNECT_ATTEMPTS,
        };

        if let Some(handle) = self.tunnels.get_mut(&tunnel_id) {
            handle.state = state.clone();
        }

        let _ = self.update_tx.send(UiUpdate::TunnelStateChanged {
            tunnel_id,
            config: None,
            state,
        });

        // Exponential backoff
        let delay = reconnect_backoff(attempt);
        info!(
            %tunnel_id,
            attempt,
            delay_secs = delay.as_secs(),
            "Reconnecting tunnel after backoff"
        );
        tokio::time::sleep(delay).await;

        // Get the tunnel config for reconnection
        let (config, ssm_client, region, profile) = {
            let Some(handle) = self.tunnels.get(&tunnel_id) else {
                debug!(%tunnel_id, "Tunnel removed during reconnect backoff");
                return;
            };
            let Some(ssm_client) = self.ssm_client.clone() else {
                error!(%tunnel_id, "No SSM client available for reconnect");
                return;
            };
            let region = self
                .aws_config
                .as_ref()
                .and_then(|c: &SdkConfig| c.region())
                .map(|r| r.to_string())
                .unwrap_or_else(|| "us-east-1".to_string());
            let profile = self
                .active_profile
                .clone()
                .unwrap_or_default();
            (handle.config.clone(), ssm_client, region, profile)
        };

        // Re-check that the tunnel still exists before making AWS calls.
        // The user may have stopped it during the backoff sleep.
        if !self.tunnels.contains_key(&tunnel_id) {
            debug!(%tunnel_id, "Tunnel removed before reconnect attempt, aborting");
            return;
        }

        match aws::ssm::start_port_forward_session(
            &ssm_client,
            &config.instance_id,
            &config.remote_host,
            config.remote_port,
            config.local_port,
            &region,
            &profile,
        )
        .await
        {
            Ok(session) => {
                let session_id = session.session_id.clone();
                match process::spawn_plugin(&session) {
                    Ok(child) => {
                        let pid = child.id().unwrap_or(0);

                        // Check tunnel still exists AFTER spawning — if it was
                        // removed, clean up the leaked resources immediately.
                        if !self.tunnels.contains_key(&tunnel_id) {
                            warn!(
                                %tunnel_id,
                                "Tunnel removed during reconnect; cleaning up orphaned session/plugin"
                            );
                            drop(child); // kill_on_drop terminates the process
                            let _ = aws::ssm::terminate_session(&ssm_client, &session_id).await;
                            return;
                        }

                        let (cancel_tx, cancel_rx) = oneshot::channel();
                        let event_tx = self.event_tx.clone();
                        let task = tokio::spawn(process::monitor_plugin(
                            child,
                            tunnel_id,
                            event_tx,
                            cancel_rx,
                        ));

                        // Spawn readiness timeout
                        let timeout_tx = self.event_tx.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(READINESS_TIMEOUT_SECS)).await;
                            let _ = timeout_tx.send(TunnelEvent::ReadinessTimeout {
                                tunnel_id,
                            });
                        });

                        // Stay in Connecting until Ready event
                        let new_state = TunnelState::Connecting;

                        // Safe to unwrap — we just checked contains_key above
                        let handle = self.tunnels.get_mut(&tunnel_id).unwrap();
                        handle.state = new_state.clone();
                        handle.session_id = Some(session_id);
                        handle.pid = Some(pid);
                        handle.cancel_tx = Some(cancel_tx);
                        handle._task = Some(task);

                        info!(%tunnel_id, pid, "Tunnel plugin spawned, waiting for readiness");

                        let _ =
                            self.update_tx.send(UiUpdate::TunnelStateChanged {
                                tunnel_id,
                                config: None,
                                state: new_state,
                            });
                    }
                    Err(e) => {
                        // Plugin spawn failed — terminate the orphaned session
                        let _ = aws::ssm::terminate_session(&ssm_client, &session_id).await;
                        warn!(
                            %tunnel_id,
                            error = %e,
                            "Failed to spawn plugin during reconnect"
                        );
                        Box::pin(self.attempt_reconnect(tunnel_id, attempt + 1))
                            .await;
                    }
                }
            }
            Err(e) => {
                warn!(
                    %tunnel_id,
                    error = %e,
                    "Failed to start SSM session during reconnect"
                );
                Box::pin(self.attempt_reconnect(tunnel_id, attempt + 1)).await;
            }
        }
    }

    async fn shutdown_all(&mut self) {
        info!("Shutting down all tunnels");

        // Cancel credential monitor
        if let Some(cancel_tx) = self.credential_cancel_tx.take() {
            let _ = cancel_tx.send(());
        }

        let tunnel_ids: Vec<TunnelId> = self.tunnels.keys().copied().collect();
        for tunnel_id in tunnel_ids {
            self.handle_stop_tunnel(tunnel_id).await;
        }
    }
}

/// Calculate the reconnect backoff delay for a given attempt number.
pub fn reconnect_backoff(attempt: u32) -> Duration {
    Duration::from_secs(2u64.saturating_pow(attempt).min(30))
}

/// Background task that periodically checks credential validity.
async fn credential_monitor(
    config: SdkConfig,
    update_tx: mpsc::UnboundedSender<UiUpdate>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            _ = interval.tick() => {
                let status = aws::config::check_credential_status(&config).await;
                let _ = update_tx.send(UiUpdate::CredentialStatus(status));
            }
            _ = &mut cancel_rx => {
                debug!("Credential monitor cancelled");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_backoff_exponential() {
        assert_eq!(reconnect_backoff(1), Duration::from_secs(2));
        assert_eq!(reconnect_backoff(2), Duration::from_secs(4));
        assert_eq!(reconnect_backoff(3), Duration::from_secs(8));
        assert_eq!(reconnect_backoff(4), Duration::from_secs(16));
    }

    #[test]
    fn reconnect_backoff_capped_at_30s() {
        assert_eq!(reconnect_backoff(5), Duration::from_secs(30)); // 2^5 = 32, capped to 30
        assert_eq!(reconnect_backoff(6), Duration::from_secs(30)); // 2^6 = 64, capped to 30
        assert_eq!(reconnect_backoff(10), Duration::from_secs(30));
    }

    #[test]
    fn max_reconnect_attempts_is_five() {
        assert_eq!(MAX_RECONNECT_ATTEMPTS, 5);
    }

    #[test]
    fn tunnel_manager_id_generation() {
        let (update_tx, _update_rx) = mpsc::unbounded_channel();
        let mut manager = TunnelManager::new(update_tx);

        let id1 = manager.next_id();
        let id2 = manager.next_id();
        let id3 = manager.next_id();

        assert_eq!(id1, TunnelId(1));
        assert_eq!(id2, TunnelId(2));
        assert_eq!(id3, TunnelId(3));
    }

    #[test]
    fn tunnel_manager_initial_state() {
        let (update_tx, _update_rx) = mpsc::unbounded_channel();
        let manager = TunnelManager::new(update_tx);

        assert!(manager.tunnels.is_empty());
        assert!(manager.aws_config.is_none());
        assert!(manager.ssm_client.is_none());
        assert!(manager.ec2_client.is_none());
        assert!(manager.active_profile.is_none());
        assert_eq!(manager.next_tunnel_id, 1);
    }

    #[tokio::test]
    async fn tunnel_manager_quit_command_exits_run_loop() {
        let (update_tx, _update_rx) = mpsc::unbounded_channel();
        let mut manager = TunnelManager::new(update_tx);

        let (command_tx, command_rx) = mpsc::unbounded_channel();
        command_tx.send(UiCommand::Quit).unwrap();

        // run() should process the Quit command and exit
        manager.run(command_rx).await;
        // If we reach here, the run loop exited successfully
    }

    #[tokio::test]
    async fn tunnel_manager_refresh_without_profile_sends_error() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let mut manager = TunnelManager::new(update_tx);

        let (command_tx, command_rx) = mpsc::unbounded_channel();
        command_tx.send(UiCommand::RefreshInstances).unwrap();
        command_tx.send(UiCommand::Quit).unwrap();

        manager.run(command_rx).await;

        // Should have received an error update about no profile selected
        let mut found_error = false;
        while let Ok(update) = update_rx.try_recv() {
            if matches!(update, UiUpdate::Error(AppError::NoProfileSelected)) {
                found_error = true;
                break;
            }
        }
        assert!(found_error, "Expected NoProfileSelected error");
    }

    #[tokio::test]
    async fn tunnel_manager_start_tunnel_without_profile_sends_error() {
        let (update_tx, mut update_rx) = mpsc::unbounded_channel();
        let mut manager = TunnelManager::new(update_tx);

        let (command_tx, command_rx) = mpsc::unbounded_channel();
        command_tx
            .send(UiCommand::StartTunnel {
                instance_id: "i-abc".to_string(),
                remote_host: "localhost".to_string(),
                remote_port: 22,
                local_port: 10022,
            })
            .unwrap();
        command_tx.send(UiCommand::Quit).unwrap();

        manager.run(command_rx).await;

        // Profile is checked first, so we always get NoProfileSelected
        // regardless of port availability.
        let mut found_error = false;
        while let Ok(update) = update_rx.try_recv() {
            if matches!(update, UiUpdate::Error(AppError::NoProfileSelected)) {
                found_error = true;
                break;
            }
        }
        assert!(found_error, "Expected NoProfileSelected error");
    }
}
