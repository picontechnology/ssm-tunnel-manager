use tokio::sync::mpsc;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

use ssm_tunnel_manager::channels::{Channels, UiCommand, UiUpdate};
use ssm_tunnel_manager::{aws, tunnel, ui};

fn main() -> anyhow::Result<()> {
    // Hide from Dock immediately — must happen before any AppKit/tao
    // initialization to prevent the Dock icon from ever appearing.
    #[cfg(target_os = "macos")]
    {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }

    // Initialize logging
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    info!("SSM Tunnel Manager v0.1.0 starting");

    // Check for session-manager-plugin availability (warn but don't block)
    if tunnel::process::is_plugin_available() {
        info!("session-manager-plugin found");
    } else {
        tracing::warn!(
            "session-manager-plugin not found. Install it from: \
             https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager-working-with-install-plugin.html"
        );
    }

    // Create channels
    let (ui_handle, backend_handle) = Channels::new();

    // Spawn tokio runtime on a background thread
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new()
            .expect("Failed to create tokio runtime");
        rt.block_on(async_main(backend_handle.command_rx, backend_handle.update_tx));
    });

    // Run the tray UI on the main thread (blocks until quit)
    ui::tray::run_event_loop(ui_handle.command_tx, ui_handle.update_rx)?;

    info!("SSM Tunnel Manager exiting");
    Ok(())
}

/// Async entry point running on the tokio runtime.
async fn async_main(
    command_rx: mpsc::UnboundedReceiver<UiCommand>,
    update_tx: mpsc::UnboundedSender<UiUpdate>,
) {
    let mut manager = tunnel::manager::TunnelManager::new(update_tx.clone());

    // Load available profiles on startup
    let profiles = aws::config::list_profiles().await;
    info!(count = profiles.len(), "Loaded AWS profiles");
    let _ = update_tx.send(UiUpdate::ProfilesLoaded(profiles));

    // Process commands from the UI
    manager.run(command_rx).await;

    info!("Async runtime shutting down");
}
