use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use tokio::sync::mpsc;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use tracing::{debug, info};

#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

use crate::channels::{UiCommand, UiUpdate};
use crate::types::TunnelState;
use crate::ui::state::UiState;
use crate::ui::webview;

/// Menu item action binding.
#[derive(Debug, Clone)]
enum MenuAction {
    ToggleDashboard,
    Quit,
}

/// Draw the base tunnel shape into an RGBA buffer.
fn draw_tunnel_shape(rgba: &mut [u8], size: u32, r: u8, g: u8, b: u8) {
    let set = |buf: &mut [u8], x: u32, y: u32, r: u8, g: u8, b: u8, alpha: u8| {
        if x < size && y < size {
            let idx = ((y * size + x) * 4) as usize;
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = alpha;
        }
    };

    let cx = 11.0_f64;
    let cy = 11.0_f64;
    let outer_r = 7.0_f64;
    let inner_r = 4.5_f64;

    for y in 0..size {
        for x in 0..size {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            let dist = (dx * dx + dy * dy).sqrt();

            if dist <= outer_r && dist >= inner_r {
                let edge_outer = (outer_r - dist).min(1.0).max(0.0);
                let edge_inner = (dist - inner_r).min(1.0).max(0.0);
                let alpha = (edge_outer.min(edge_inner) * 220.0) as u8;
                if alpha > 0 {
                    set(rgba, x, y, r, g, b, alpha);
                }
            }

            if (y == 10 || y == 12) && x <= 6 {
                let fade = if x == 0 { 100 } else { 200 };
                set(rgba, x, y, r, g, b, fade);
            }

            if (y == 10 || y == 12) && x >= 16 {
                let fade = if x == 21 { 100 } else { 200 };
                set(rgba, x, y, r, g, b, fade);
            }

            if dist <= 1.5 {
                let alpha = ((1.5 - dist).min(1.0) * 180.0) as u8;
                set(rgba, x, y, r, g, b, alpha);
            }
        }
    }
}

/// Create the idle icon (template mode — monochrome, adapts to light/dark).
fn create_idle_icon() -> Icon {
    let size = 22u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    draw_tunnel_shape(&mut rgba, size, 0, 0, 0);
    Icon::from_rgba(rgba, size, size).expect("Failed to create idle icon")
}

/// Create the active icon (non-template — tunnel shape + green status dot).
fn create_active_icon() -> Icon {
    let size = 22u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    draw_tunnel_shape(&mut rgba, size, 0, 0, 0);

    let dot_cx = 18.0_f64;
    let dot_cy = 18.0_f64;
    let dot_r = 3.0_f64;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f64 - dot_cx;
            let dy = y as f64 - dot_cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= dot_r {
                let idx = ((y * size + x) * 4) as usize;
                let edge = (dot_r - dist).min(1.0);
                let alpha = (edge * 255.0) as u8;
                rgba[idx] = 52;
                rgba[idx + 1] = 199;
                rgba[idx + 2] = 89;
                rgba[idx + 3] = alpha;
            }
        }
    }

    Icon::from_rgba(rgba, size, size).expect("Failed to create active icon")
}

/// Build the simplified tray menu.
/// Returns the menu and a map of menu item IDs to actions.
fn build_menu(
    dashboard_visible: bool,
) -> (Menu, Vec<(String, MenuAction)>) {
    let menu = Menu::new();
    let mut actions = Vec::new();

    let title = MenuItem::new("SSM Tunnel Manager v0.1.0", false, None);
    let _ = menu.append(&title);
    let _ = menu.append(&PredefinedMenuItem::separator());

    let dashboard_label = if dashboard_visible {
        "Hide Dashboard"
    } else {
        "Show Dashboard"
    };
    let dashboard_item = MenuItem::new(dashboard_label, true, None);
    actions.push((dashboard_item.id().0.clone(), MenuAction::ToggleDashboard));
    let _ = menu.append(&dashboard_item);

    let _ = menu.append(&PredefinedMenuItem::separator());

    let quit_item = MenuItem::new("Quit", true, None);
    actions.push((quit_item.id().0.clone(), MenuAction::Quit));
    let _ = menu.append(&quit_item);

    (menu, actions)
}

/// Run the main event loop on the main thread.
pub fn run_event_loop(
    command_tx: mpsc::UnboundedSender<UiCommand>,
    mut update_rx: mpsc::UnboundedReceiver<UiUpdate>,
) -> anyhow::Result<()> {
    let event_loop = EventLoopBuilder::new().build();

    // Create the dashboard window (hidden initially)
    let window = WindowBuilder::new()
        .with_title("SSM Tunnel Manager")
        .with_inner_size(LogicalSize::new(600.0, 500.0))
        .with_visible(false)
        .build(&event_loop)
        .map_err(|e| anyhow::anyhow!("Failed to create window: {}", e))?;

    // Create webview inside the window
    let wv = webview::create_webview(&window, command_tx.clone());

    let mut state = UiState::new();
    let mut dashboard_visible = false;

    // Build initial tray menu
    let (menu, mut action_list) = build_menu(dashboard_visible);

    let tray_icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("SSM Tunnel Manager")
        .with_icon(create_idle_icon())
        .with_icon_as_template(true)
        .build()
        .map_err(|e| anyhow::anyhow!("Failed to create tray icon: {}", e))?;

    info!("Tray icon created, entering event loop");

    let menu_event_rx = MenuEvent::receiver();
    let mut icon_is_active = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(100));

        // Handle window close → hide instead of destroy
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = &event
        {
            window.set_visible(false);
            dashboard_visible = false;

            #[cfg(target_os = "macos")]
            {
                let mtm = unsafe { MainThreadMarker::new_unchecked() };
                let app = NSApplication::sharedApplication(mtm);
                app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            }

            // Rebuild menu to show "Show Dashboard"
            let (new_menu, new_actions) = build_menu(dashboard_visible);
            action_list = new_actions;
            tray_icon.set_menu(Some(Box::new(new_menu)));
            return;
        }

        // Drain all pending UI updates
        let mut needs_update = false;
        loop {
            match update_rx.try_recv() {
                Ok(update) => {
                    if state.apply_update(update) {
                        needs_update = true;
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    info!("Update channel disconnected, exiting event loop");
                    *control_flow = ControlFlow::Exit;
                    return;
                }
            }
        }

        // Push state to webview if changed
        if needs_update {
            if dashboard_visible {
                webview::push_state(&wv, &state);
            }

            // Update tray icon based on active tunnels
            let has_active = state.tunnels.iter().any(|t| {
                matches!(t.state, TunnelState::Connected { .. })
            });
            if has_active != icon_is_active {
                icon_is_active = has_active;
                if has_active {
                    let _ = tray_icon.set_icon(Some(create_active_icon()));
                    tray_icon.set_icon_as_template(false);
                } else {
                    let _ = tray_icon.set_icon(Some(create_idle_icon()));
                    tray_icon.set_icon_as_template(true);
                }
                debug!(active = has_active, "Icon updated");
            }
        }

        // Process menu events
        if let Ok(event) = menu_event_rx.try_recv() {
            let action = action_list
                .iter()
                .find(|(id, _)| *id == event.id().0)
                .map(|(_, a)| a.clone());

            if let Some(action) = action {
                match action {
                    MenuAction::ToggleDashboard => {
                        dashboard_visible = !dashboard_visible;
                        if dashboard_visible {
                            // Push current state before showing
                            webview::push_state(&wv, &state);
                            window.set_visible(true);
                            window.set_focus();

                            #[cfg(target_os = "macos")]
                            {
                                let mtm = unsafe { MainThreadMarker::new_unchecked() };
                                let app = NSApplication::sharedApplication(mtm);
                                app.setActivationPolicy(
                                    NSApplicationActivationPolicy::Regular,
                                );
                            }
                        } else {
                            window.set_visible(false);

                            #[cfg(target_os = "macos")]
                            {
                                let mtm = unsafe { MainThreadMarker::new_unchecked() };
                                let app = NSApplication::sharedApplication(mtm);
                                app.setActivationPolicy(
                                    NSApplicationActivationPolicy::Accessory,
                                );
                            }
                        }

                        // Rebuild menu to toggle label
                        let (new_menu, new_actions) = build_menu(dashboard_visible);
                        action_list = new_actions;
                        tray_icon.set_menu(Some(Box::new(new_menu)));
                    }
                    MenuAction::Quit => {
                        info!("User requested quit");
                        let _ = command_tx.send(UiCommand::Quit);
                        *control_flow = ControlFlow::Exit;
                    }
                }
            }
        }
    })
}
