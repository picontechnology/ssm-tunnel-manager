use serde::Serialize;
use thiserror::Error;

#[derive(Error, Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppError {
    #[error("AWS SDK error: {message}")]
    AwsSdk { message: String, retryable: bool },

    #[error("No AWS profile selected")]
    NoProfileSelected,

    #[error("session-manager-plugin not found at expected paths")]
    PluginNotFound,

    #[error("Tunnel error: {message}")]
    Tunnel { message: String },

    #[error("Port {port} is already in use")]
    PortInUse { port: u16 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_aws_sdk_error() {
        let err = AppError::AwsSdk {
            message: "throttled".to_string(),
            retryable: true,
        };
        assert_eq!(format!("{}", err), "AWS SDK error: throttled");
    }

    #[test]
    fn display_no_profile_selected() {
        let err = AppError::NoProfileSelected;
        assert_eq!(format!("{}", err), "No AWS profile selected");
    }

    #[test]
    fn display_plugin_not_found() {
        let err = AppError::PluginNotFound;
        assert_eq!(
            format!("{}", err),
            "session-manager-plugin not found at expected paths"
        );
    }

    #[test]
    fn display_tunnel_error() {
        let err = AppError::Tunnel {
            message: "spawn failed".to_string(),
        };
        assert_eq!(format!("{}", err), "Tunnel error: spawn failed");
    }

    #[test]
    fn display_port_in_use() {
        let err = AppError::PortInUse { port: 8080 };
        assert_eq!(format!("{}", err), "Port 8080 is already in use");
    }

    #[test]
    fn error_is_clone() {
        let err = AppError::AwsSdk {
            message: "test".to_string(),
            retryable: false,
        };
        let cloned = err.clone();
        assert_eq!(format!("{}", err), format!("{}", cloned));
    }

    #[test]
    fn error_is_debug() {
        let err = AppError::PluginNotFound;
        let debug = format!("{:?}", err);
        assert!(debug.contains("PluginNotFound"));
    }
}
