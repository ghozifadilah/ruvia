use serde_json::json;

use crate::core::request::HttpMethod;
use crate::settings::{McpConfirmationPolicy, McpSettings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpPermission {
    Read,
    Create,
    Edit,
    Execute,
    Delete,
}

impl McpPermission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Create => "create",
            Self::Edit => "edit",
            Self::Execute => "execute",
            Self::Delete => "delete",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Create => "Create",
            Self::Edit => "Edit",
            Self::Execute => "Execute",
            Self::Delete => "Delete",
        }
    }
}

#[derive(Debug, Clone)]
pub enum PolicyError {
    Disabled(String),
    PermissionDenied {
        permission: McpPermission,
        tool: String,
    },
    ConfirmationRequired {
        action: String,
        reason: String,
        preview: serde_json::Value,
    },
}

impl PolicyError {
    pub fn to_message(&self) -> String {
        match self {
            Self::Disabled(msg) => msg.clone(),
            Self::PermissionDenied { permission, tool } => format!(
                "MCP permission '{}' is disabled. Enable it in Ruvia Settings -> Integrations -> MCP to use tool '{tool}'.",
                permission.label()
            ),
            Self::ConfirmationRequired { action, reason, .. } => {
                format!("Confirmation required before {action}: {reason}. Re-call with confirmed=true after user approval.")
            }
        }
    }

    pub fn to_payload(&self) -> serde_json::Value {
        match self {
            Self::Disabled(msg) => json!({
                "error": "mcp_disabled",
                "message": msg,
            }),
            Self::PermissionDenied { permission, tool } => json!({
                "error": "permission_denied",
                "permission": permission.as_str(),
                "tool": tool,
                "message": self.to_message(),
            }),
            Self::ConfirmationRequired {
                action,
                reason,
                preview,
            } => json!({
                "error": "confirmation_required",
                "confirmation_required": true,
                "action": action,
                "reason": reason,
                "preview": preview,
                "message": self.to_message(),
            }),
        }
    }
}

pub fn check_enabled(settings: &McpSettings) -> Result<(), PolicyError> {
    if settings.enabled {
        Ok(())
    } else {
        Err(PolicyError::Disabled(
            "MCP integration is disabled in Ruvia. Enable it in Settings -> Integrations -> MCP."
                .to_string(),
        ))
    }
}

pub fn check_permission(
    settings: &McpSettings,
    permission: McpPermission,
    tool: &str,
) -> Result<(), PolicyError> {
    let allowed = match permission {
        McpPermission::Read => settings.permissions.read,
        McpPermission::Create => settings.permissions.create,
        McpPermission::Edit => settings.permissions.edit,
        McpPermission::Execute => settings.permissions.execute,
        McpPermission::Delete => settings.permissions.delete,
    };
    if allowed {
        Ok(())
    } else {
        Err(PolicyError::PermissionDenied {
            permission,
            tool: tool.to_string(),
        })
    }
}

pub fn is_safe_method(method: &HttpMethod) -> bool {
    matches!(
        method,
        HttpMethod::Get | HttpMethod::Head | HttpMethod::Options
    )
}

pub fn check_execution_confirmation(
    settings: &McpSettings,
    method: &HttpMethod,
    confirmed: bool,
    action: &str,
    preview: serde_json::Value,
) -> Result<(), PolicyError> {
    if confirmed {
        return Ok(());
    }
    match settings.confirmation_policy {
        McpConfirmationPolicy::AlwaysAsk => Err(PolicyError::ConfirmationRequired {
            action: action.to_string(),
            reason: format!(
                "confirmation policy is set to 'Always confirm' (method {})",
                method.as_str()
            ),
            preview,
        }),
        McpConfirmationPolicy::AllowSafeMethods => {
            if is_safe_method(method) {
                Ok(())
            } else {
                Err(PolicyError::ConfirmationRequired {
                    action: action.to_string(),
                    reason: format!(
                        "method '{}' is not auto-allowed under 'Auto-allow GET / HEAD / OPTIONS'",
                        method.as_str()
                    ),
                    preview,
                })
            }
        }
        McpConfirmationPolicy::AllowAll => Ok(()),
    }
}

pub fn check_delete_confirmation(
    confirmed: bool,
    preview: serde_json::Value,
) -> Result<(), PolicyError> {
    check_delete_confirmation_for("deleting request", confirmed, preview)
}

pub fn check_delete_confirmation_for(
    action: &str,
    confirmed: bool,
    preview: serde_json::Value,
) -> Result<(), PolicyError> {
    if confirmed {
        Ok(())
    } else {
        Err(PolicyError::ConfirmationRequired {
            action: action.to_string(),
            reason: "destructive delete operations always require explicit confirmation"
                .to_string(),
            preview,
        })
    }
}
