use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::error::AppError;
use crate::aws::ssm::SessionResponse;
use crate::types::TunnelId;

/// Known install locations for session-manager-plugin on macOS.
const PLUGIN_PATHS: &[&str] = &[
    "session-manager-plugin",
    "/usr/local/sessionmanagerplugin/bin/session-manager-plugin",
];

/// Internal events from tunnel monitoring tasks back to the TunnelManager.
#[derive(Debug)]
pub enum TunnelEvent {
    /// Plugin stdout indicates the local port is open and listening.
    Ready {
        tunnel_id: TunnelId,
    },
    Exited {
        tunnel_id: TunnelId,
        clean: bool,
    },
    Crashed {
        tunnel_id: TunnelId,
        code: Option<i32>,
        stderr: String,
    },
    /// Readiness was not detected within the timeout window.
    ReadinessTimeout {
        tunnel_id: TunnelId,
    },
}

/// Find the session-manager-plugin binary.
pub fn find_plugin() -> Result<PathBuf, AppError> {
    for path_str in PLUGIN_PATHS {
        let path = PathBuf::from(path_str);

        // For absolute paths, check existence directly
        if path.is_absolute() {
            if path.exists() {
                debug!(path = %path.display(), "Found session-manager-plugin");
                return Ok(path);
            }
            continue;
        }

        // For relative/bare names, check if it's in PATH
        if let Ok(output) = std::process::Command::new("which")
            .arg(path_str)
            .output()
        {
            if output.status.success() {
                let resolved = String::from_utf8_lossy(&output.stdout)
                    .trim()
                    .to_string();
                let resolved_path = PathBuf::from(&resolved);
                debug!(path = %resolved_path.display(), "Found session-manager-plugin in PATH");
                return Ok(resolved_path);
            }
        }
    }

    Err(AppError::PluginNotFound)
}

/// Check if the session-manager-plugin is available.
pub fn is_plugin_available() -> bool {
    find_plugin().is_ok()
}

/// Spawn a session-manager-plugin process for port forwarding.
pub fn spawn_plugin(session: &SessionResponse) -> Result<Child, AppError> {
    let plugin_path = find_plugin()?;

    info!(
        plugin = %plugin_path.display(),
        session_id = %session.session_id,
        "Spawning session-manager-plugin"
    );

    let child = Command::new(&plugin_path)
        .arg(&session.response_json)
        .arg(&session.region)
        .arg("StartSession")
        .arg(&session.profile)
        .arg(&session.request_params_json)
        .arg(&session.endpoint)
        .env("AWS_PROFILE", &session.profile)
        .env("AWS_REGION", &session.region)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::Tunnel {
            message: format!("Failed to spawn plugin: {}", e),
        })?;

    Ok(child)
}

/// Monitor a running plugin process. Reads stdout to detect when the port
/// is open and sends a `Ready` event. All stdout/stderr lines are logged
/// via `tracing`. Returns when the process exits or is cancelled.
pub async fn monitor_plugin(
    mut child: Child,
    tunnel_id: TunnelId,
    event_tx: mpsc::UnboundedSender<TunnelEvent>,
    mut cancel_rx: tokio::sync::oneshot::Receiver<()>,
) {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    // Spawn stderr reader for logging
    if let Some(stderr) = stderr {
        let tid = tunnel_id;
        tokio::spawn(async move {
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                debug!(%tid, stderr = %line, "plugin stderr");
            }
        });
    }

    // Read stdout lines for readiness detection and logging
    let mut ready_sent = false;
    if let Some(stdout) = stdout {
        let reader = BufReader::new(stdout);
        let mut lines = reader.lines();
        loop {
            tokio::select! {
                line_result = lines.next_line() => {
                    match line_result {
                        Ok(Some(line)) => {
                            debug!(%tunnel_id, stdout = %line, "plugin stdout");
                            if !ready_sent && line.contains("Port") && line.contains("opened for sessionId") {
                                info!(%tunnel_id, "Plugin reports port is open");
                                let _ = event_tx.send(TunnelEvent::Ready { tunnel_id });
                                ready_sent = true;
                            }
                        }
                        Ok(None) => break, // stdout closed
                        Err(e) => {
                            warn!(%tunnel_id, error = %e, "Error reading plugin stdout");
                            break;
                        }
                    }
                }
                _ = &mut cancel_rx => {
                    info!(%tunnel_id, "Cancelling plugin process");
                    if let Err(e) = child.kill().await {
                        warn!(%tunnel_id, error = %e, "Failed to kill plugin process");
                    }
                    return;
                }
            }
        }
    }

    // stdout closed — wait for process to fully exit
    tokio::select! {
        status = child.wait() => {
            match status {
                Ok(exit) if exit.success() => {
                    info!(%tunnel_id, "Plugin exited cleanly");
                    let _ = event_tx.send(TunnelEvent::Exited {
                        tunnel_id,
                        clean: true,
                    });
                }
                Ok(exit) => {
                    warn!(
                        %tunnel_id,
                        code = ?exit.code(),
                        "Plugin exited with error"
                    );
                    let _ = event_tx.send(TunnelEvent::Crashed {
                        tunnel_id,
                        code: exit.code(),
                        stderr: String::new(),
                    });
                }
                Err(e) => {
                    error!(%tunnel_id, error = %e, "Failed to wait on plugin process");
                    let _ = event_tx.send(TunnelEvent::Crashed {
                        tunnel_id,
                        code: None,
                        stderr: e.to_string(),
                    });
                }
            }
        }
        _ = &mut cancel_rx => {
            info!(%tunnel_id, "Cancelling plugin process");
            if let Err(e) = child.kill().await {
                warn!(%tunnel_id, error = %e, "Failed to kill plugin process");
            }
        }
    }
}

/// Check if a local port is available for binding.
pub fn check_port_available(port: u16) -> Result<(), AppError> {
    match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(_) => Ok(()), // Port is free (listener dropped immediately)
        Err(_) => Err(AppError::PortInUse { port }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn check_port_available_free_port() {
        // Port 0 asks the OS for a free port; bind it, get the port, drop the listener
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener); // free the port
        assert!(check_port_available(port).is_ok());
    }

    #[test]
    fn check_port_available_occupied_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Listener still held, port is in use
        let result = check_port_available(port);
        assert!(result.is_err());
        match result.unwrap_err() {
            AppError::PortInUse { port: p } => assert_eq!(p, port),
            other => panic!("Expected PortInUse, got {:?}", other),
        }
    }

    #[test]
    fn find_plugin_returns_path_or_not_found() {
        // We can't guarantee the plugin is installed, but we can verify the return types
        match find_plugin() {
            Ok(path) => {
                assert!(path.exists());
            }
            Err(AppError::PluginNotFound) => {
                // Expected in CI / environments without the plugin
            }
            Err(other) => panic!("Unexpected error type: {:?}", other),
        }
    }

    #[test]
    fn is_plugin_available_returns_bool() {
        // Just verify it doesn't panic
        let _available = is_plugin_available();
    }

    #[test]
    fn tunnel_event_debug_format() {
        let event = TunnelEvent::Exited {
            tunnel_id: TunnelId(1),
            clean: true,
        };
        let debug = format!("{:?}", event);
        assert!(debug.contains("Exited"));
        assert!(debug.contains("tunnel_id"));

        let event = TunnelEvent::Crashed {
            tunnel_id: TunnelId(2),
            code: Some(1),
            stderr: "error msg".to_string(),
        };
        let debug = format!("{:?}", event);
        assert!(debug.contains("Crashed"));
        assert!(debug.contains("error msg"));
    }

    #[test]
    fn plugin_paths_contains_expected_entries() {
        assert!(PLUGIN_PATHS.len() >= 2);
        assert!(PLUGIN_PATHS.contains(&"session-manager-plugin"));
        assert!(PLUGIN_PATHS
            .contains(&"/usr/local/sessionmanagerplugin/bin/session-manager-plugin"));
    }

    #[tokio::test]
    async fn monitor_plugin_cancel_kills_child() {
        // Spawn a simple long-running process (sleep) as a stand-in for the plugin
        let child = tokio::process::Command::new("sleep")
            .arg("60")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        let pid = child.id().unwrap();
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        let (event_tx, _event_rx) = mpsc::unbounded_channel();

        let tunnel_id = TunnelId(99);

        // Spawn the monitor
        let handle = tokio::spawn(monitor_plugin(child, tunnel_id, event_tx, cancel_rx));

        // Give it a moment to start, then cancel
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel_tx.send(()).unwrap();

        // The monitor should finish
        handle.await.unwrap();

        // The process should be dead
        // Use kill(0) to check if the process exists
        unsafe {
            let result = libc::kill(pid as i32, 0);
            assert_ne!(result, 0, "Process should be dead after cancel");
        }
    }

    #[tokio::test]
    async fn monitor_plugin_detects_clean_exit() {
        // Spawn a process that exits immediately with success
        let child = tokio::process::Command::new("true")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let tunnel_id = TunnelId(100);

        tokio::spawn(monitor_plugin(child, tunnel_id, event_tx, cancel_rx))
            .await
            .unwrap();

        let event = event_rx.recv().await.unwrap();
        match event {
            TunnelEvent::Exited { tunnel_id: tid, clean } => {
                assert_eq!(tid, TunnelId(100));
                assert!(clean);
            }
            _ => panic!("Expected clean Exited event"),
        }
    }

    #[tokio::test]
    async fn monitor_plugin_detects_crash() {
        // Spawn a process that exits with failure
        let child = tokio::process::Command::new("false")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        let (_cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let tunnel_id = TunnelId(101);

        tokio::spawn(monitor_plugin(child, tunnel_id, event_tx, cancel_rx))
            .await
            .unwrap();

        let event = event_rx.recv().await.unwrap();
        match event {
            TunnelEvent::Crashed {
                tunnel_id: tid,
                code,
                ..
            } => {
                assert_eq!(tid, TunnelId(101));
                // `false` exits with code 1
                assert_eq!(code, Some(1));
            }
            _ => panic!("Expected Crashed event"),
        }
    }
}
