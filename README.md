<p align="center">
  <h1 align="center">SSM Tunnel Manager</h1>
  <p align="center">
    A lightweight macOS menu bar app for managing AWS SSM port-forwarding tunnels.
    <br />
    Built with Rust. No Electron. No overhead.
  </p>
</p>

<p align="center">
  <a href="#installation">Installation</a> &bull;
  <a href="#usage">Usage</a> &bull;
  <a href="#features">Features</a> &bull;
  <a href="#building-from-source">Build</a> &bull;
  <a href="#contributing">Contributing</a>
</p>

---

## Why?

Managing SSM tunnels through the CLI is tedious. You need to remember instance IDs, juggle multiple terminal windows, and manually restart tunnels when they drop.

**SSM Tunnel Manager** puts all of that in your menu bar:

- Pick an AWS profile
- Browse SSM-eligible instances and RDS databases
- Start tunnels with a click through a full dashboard UI
- Auto-reconnect when they drop
- See connection status at a glance (green dot = connected)

No browser windows, no Electron apps, no Java. Just a ~25 MB native binary that sips memory.

## Features

- **Dashboard window** — full HTML/CSS form UI powered by a native WebKit webview (wry)
- **Menu bar native** — lives in the macOS menu bar, hidden from the Dock
- **AWS profile switching** — reads `~/.aws/config` and `~/.aws/credentials`, supports SSO
- **Instance discovery** — filters to running EC2 instances with online SSM agents
- **RDS/Aurora discovery** — lists databases with auto-filled endpoints and ports
- **Port forwarding** — creates tunnels via `AWS-StartPortForwardingSessionToRemoteHost`
- **Auto-reconnect** — exponential backoff (2s, 4s, 8s, 16s, 30s), up to 5 attempts
- **Credential monitoring** — warns when credentials are expiring soon
- **Multiple tunnels** — manage several tunnels concurrently
- **Status indicator** — green dot on the menu bar icon when tunnels are active
- **Dark mode** — dashboard adapts to macOS light/dark mode
- **Graceful shutdown** — cleans up child processes and SSM sessions on quit

## Installation

### Download

Grab the latest `.dmg` from the [Releases](../../releases) page, open it, and drag **SSM Tunnel Manager** to Applications.

### Prerequisites

1. **session-manager-plugin** (required)
   ```bash
   brew install --cask session-manager-plugin
   ```
   Or install manually from [AWS docs](https://docs.aws.amazon.com/systems-manager/latest/userguide/session-manager-working-with-install-plugin.html).

2. **AWS credentials configured** — at least one profile in `~/.aws/config`

3. **IAM permissions** for the profile:
   ```
   ssm:StartSession
   ssm:TerminateSession
   ssm:DescribeInstanceInformation
   ec2:DescribeInstances
   rds:DescribeDBInstances
   rds:DescribeDBClusters
   ```

## Usage

1. Launch the app — a tunnel icon appears in the menu bar
2. Click the icon and select **Show Dashboard**
3. Select an AWS profile from the dropdown — instances and databases load automatically
4. Pick an instance, select a database target (or enter a custom host), and click **Connect**
5. Active tunnels appear in the dashboard with status badges and stop buttons
6. The menu bar icon shows a **green dot** while tunnels are active
7. Close the dashboard window — the app keeps running in the menu bar
8. Click **Quit** from the tray menu to exit (all sessions are terminated cleanly)

### Dashboard

The dashboard provides a single-window interface for all tunnel management:

- **Profile selector** — switch AWS profiles
- **New Tunnel form** — instance dropdown, database/target selector, remote host/port, local port
- **Active tunnels** — live status badges (Connecting/Connected/Reconnecting/Error), Stop and Stop All buttons
- **Credential status** — badge showing Valid/Expiring/Expired
- **Error banner** — displays errors inline

### Environment Variables

| Variable | Description |
|----------|-------------|
| `RUST_LOG` | Log level (`error`, `warn`, `info`, `debug`, `trace`) |
| `AWS_CONFIG_FILE` | Override path to AWS config file |
| `AWS_SHARED_CREDENTIALS_FILE` | Override path to AWS credentials file |
| `AWS_PROFILE` | Default AWS profile (if not selected via menu) |

```bash
# Run with debug logging
RUST_LOG=debug /Applications/SSM\ Tunnel\ Manager.app/Contents/MacOS/ssm-tunnel-manager
```

## Building from Source

### Requirements

- Rust 1.75+ ([rustup.rs](https://rustup.rs/))
- macOS 12+
- Xcode Command Line Tools (`xcode-select --install`)

### Build

```bash
git clone https://github.com/yourname/ssm-tunnel-manager.git
cd ssm-tunnel-manager

# Debug build
cargo build

# Release build
cargo build --release

# Run directly
cargo run
```

### Create DMG

```bash
make dmg
# Output: build/SSM-Tunnel-Manager-0.1.0.dmg
```

For distribution signing:

```bash
SIGNING_IDENTITY="Developer ID Application: Your Name" make dmg
```

### Run Tests

```bash
# Unit + integration tests
cargo test

# With real AWS credentials
AWS_TEST_PROFILE=my-profile cargo test --test integration_aws
```

## Architecture

```
┌─────────────────────────────────────────────────────────┐
│                    Main Thread                           │
│  ┌─────────────────────────────────────────────────┐    │
│  │  tao EventLoop + tray-icon (macOS AppKit)       │    │
│  │  + wry WebView (WebKit dashboard)               │    │
│  │  Menu bar icon, dashboard window, IPC           │    │
│  └──────────────┬──────────────────▲───────────────┘    │
│                 │ UiCommand        │ UiUpdate            │
│                 ▼                  │                     │
│  ┌──────────────┴──────────────────┴───────────────┐    │
│  │              mpsc channels                       │    │
│  └──────────────┬──────────────────▲───────────────┘    │
│                 │                  │                     │
├─────────────────┼──────────────────┼────────────────────┤
│                 │  Background Thread (Tokio)             │
│                 ▼                  │                     │
│  ┌─────────────────────────────────────────────────┐    │
│  │  TunnelManager                                   │    │
│  │  ├── AWS config/credential loading               │    │
│  │  ├── EC2 instance discovery                      │    │
│  │  ├── RDS/Aurora database discovery               │    │
│  │  ├── SSM session management                      │    │
│  │  ├── session-manager-plugin spawning             │    │
│  │  ├── Health monitoring + auto-reconnect          │    │
│  │  └── Credential expiration monitoring            │    │
│  └─────────────────────────────────────────────────┘    │
└─────────────────────────────────────────────────────────┘
```

### Project Structure

```
src/
  lib.rs            Public module exports
  main.rs           Entry point, runtime setup
  error.rs          Error types (thiserror)
  types.rs          Core types (TunnelId, TunnelState, TunnelConfig, etc.)
  channels.rs       Channel message types (UiCommand, UiUpdate)
  aws/
    config.rs       AWS credential loading, profile enumeration
    ec2.rs          EC2 instance discovery (SSM-eligible filtering)
    rds.rs          RDS/Aurora database discovery
    ssm.rs          SSM StartSession / TerminateSession
  tunnel/
    manager.rs      Tunnel lifecycle, command loop, reconnection logic
    process.rs      session-manager-plugin spawning and monitoring
  ui/
    tray.rs         Menu bar icon, simplified tray menu, native event loop
    state.rs        UI state management
    webview.rs      wry WebView creation, IPC handling, state push

assets/
  dashboard.html    Dashboard UI (HTML/CSS/JS, embedded via include_str!)
  AppIcon.icns      Application icon
  Info.plist        macOS app bundle metadata

tests/
  integration.rs      Mock-based integration tests
  integration_aws.rs  Real AWS integration tests (gated by env var)
```

## Troubleshooting

<details>
<summary><b>"session-manager-plugin not found"</b></summary>

Install the plugin:
```bash
brew install --cask session-manager-plugin
```
The app checks `PATH` and `/usr/local/sessionmanagerplugin/bin/`.
</details>

<details>
<summary><b>"No SSM instances found"</b></summary>

- Verify EC2 instances have the SSM agent installed and running
- Instances must be in `running` state
- Check IAM permissions include `ssm:DescribeInstanceInformation` and `ec2:DescribeInstances`
- Try `aws ssm describe-instance-information --profile your-profile` to debug
</details>

<details>
<summary><b>"Credential error" / "Expired"</b></summary>

For SSO profiles:
```bash
aws sso login --profile your-profile
```

For IAM credentials, verify they are still valid in `~/.aws/credentials`.
</details>

<details>
<summary><b>App doesn't appear in menu bar</b></summary>

- Check System Settings > Privacy & Security for any blocked app warnings
- Try running from terminal to see logs:
  ```bash
  RUST_LOG=debug /Applications/SSM\ Tunnel\ Manager.app/Contents/MacOS/ssm-tunnel-manager
  ```
</details>

<details>
<summary><b>Tunnel disconnects frequently</b></summary>

- Check network stability
- Verify credentials aren't expiring (the dashboard shows credential status)
- The app auto-reconnects up to 5 times with exponential backoff
- Check logs for specific error messages
</details>

## Roadmap

- [ ] Tunnel presets / favorites
- [ ] Notifications for tunnel events
- [ ] Launch at login option
- [ ] Universal binary (Intel + Apple Silicon)

## Contributing

Contributions are welcome! Please:

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/amazing-feature`)
3. Make your changes
4. Run tests (`cargo test`)
5. Run clippy (`cargo clippy -- -D warnings`)
6. Commit your changes (`git commit -m 'Add amazing feature'`)
7. Push to the branch (`git push origin feature/amazing-feature`)
8. Open a Pull Request

## Security

- No credentials are stored by this application
- All credential resolution follows the standard [AWS credential provider chain](https://docs.aws.amazon.com/sdk-for-rust/latest/dg/credentials.html)
- SSM sessions are terminated on tunnel stop and app quit
- The app runs entirely locally — no telemetry, no network calls except to AWS APIs

If you discover a security vulnerability, please report it via [GitHub Security Advisories](../../security/advisories/new) rather than opening a public issue.

## License

This project is licensed under the MIT License — see the [LICENSE](LICENSE) file for details.

## Acknowledgments

- [AWS SDK for Rust](https://github.com/awslabs/aws-sdk-rust)
- [tray-icon](https://github.com/tauri-apps/tray-icon) by the Tauri team
- [tao](https://github.com/tauri-apps/tao) for cross-platform event loop
- [wry](https://github.com/tauri-apps/wry) for native WebKit webview
- [tokio](https://tokio.rs/) async runtime
