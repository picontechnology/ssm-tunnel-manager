use serde::Deserialize;
use tao::window::Window;
use tokio::sync::mpsc;
use tracing::{debug, warn};
use wry::WebView;

use crate::channels::UiCommand;
use crate::types::TunnelId;
use crate::ui::state::UiState;

/// IPC messages sent from JS to Rust.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum IpcMessage {
    SelectProfile { payload: String },
    RefreshInstances,
    StartTunnel { payload: StartTunnelPayload },
    StopTunnel { payload: StopTunnelPayload },
    StopAllTunnels,
    Quit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartTunnelPayload {
    instance_id: String,
    remote_host: String,
    remote_port: u16,
    local_port: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StopTunnelPayload {
    tunnel_id: u64,
}

/// Create a webview inside the given window with an IPC handler that
/// forwards messages to the command channel.
pub fn create_webview(
    window: &Window,
    command_tx: mpsc::UnboundedSender<UiCommand>,
) -> WebView {
    let html = include_str!("../../assets/dashboard.html");

    let builder = wry::WebViewBuilder::new()
        .with_html(html)
        .with_ipc_handler(move |msg: wry::http::Request<String>| {
            let body = msg.body();
            match serde_json::from_str::<IpcMessage>(body) {
                Ok(ipc_msg) => {
                    debug!(?ipc_msg, "IPC message received");
                    let cmd = match ipc_msg {
                        IpcMessage::SelectProfile { payload } => {
                            UiCommand::SelectProfile(payload)
                        }
                        IpcMessage::RefreshInstances => UiCommand::RefreshInstances,
                        IpcMessage::StartTunnel { payload } => UiCommand::StartTunnel {
                            instance_id: payload.instance_id,
                            remote_host: payload.remote_host,
                            remote_port: payload.remote_port,
                            local_port: payload.local_port,
                        },
                        IpcMessage::StopTunnel { payload } => UiCommand::StopTunnel {
                            tunnel_id: TunnelId(payload.tunnel_id),
                        },
                        IpcMessage::StopAllTunnels => UiCommand::StopAllTunnels,
                        IpcMessage::Quit => UiCommand::Quit,
                    };
                    let _ = command_tx.send(cmd);
                }
                Err(e) => {
                    warn!(%e, body, "Failed to parse IPC message");
                }
            }
        });

    builder.build(window).expect("Failed to create webview")
}

/// Push the full UI state to the webview as JSON.
pub fn push_state(webview: &WebView, state: &UiState) {
    let json = state.to_json();
    let script = format!("window.__updateState({})", json);
    if let Err(e) = webview.evaluate_script(&script) {
        warn!(%e, "Failed to push state to webview");
    }
}
