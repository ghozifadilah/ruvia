use serde_json::{json, Value};

use crate::mcp::policy::McpPermission;

#[derive(Debug, Clone)]
pub struct McpToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub required_permission: McpPermission,
    pub input_schema: Value,
}

impl McpToolDefinition {
    pub fn to_mcp_json(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
        })
    }
}

/// Complete catalog of all 32 MCP tools exposed by Ruvia (collections, folders, requests, environments, history, and flows).
pub fn tool_definitions() -> Vec<McpToolDefinition> {
    let kv_item_schema = json!({
        "type": "object",
        "properties": {
            "key": { "type": "string" },
            "value": { "type": "string" },
            "description": { "type": "string" },
            "enabled": { "type": "boolean" }
        },
        "required": ["key", "value"]
    });

    let body_schema = json!({
        "type": "object",
        "description": "Request body: { kind: 'none'|'json'|'text'|'xml'|'html'|'form_urlencoded', content?: string, fields?: [{key,value,enabled}] }",
        "properties": {
            "kind": { "type": "string", "enum": ["none", "json", "text", "xml", "html", "form_urlencoded"] },
            "content": { "type": "string" },
            "fields": { "type": "array", "items": kv_item_schema }
        }
    });

    vec![
        // --- Read / Discovery (9 tools) ---
        McpToolDefinition {
            name: "list_workspaces",
            description: "List all local Ruvia workspaces.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
        },
        McpToolDefinition {
            name: "list_collections",
            description: "List collections in a workspace (defaults to the active or first workspace).",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string", "description": "Optional workspace UUID." }
                }
            }),
        },
        McpToolDefinition {
            name: "list_folders",
            description: "List folders inside a collection.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "Collection UUID." }
                },
                "required": ["collection_id"]
            }),
        },
        McpToolDefinition {
            name: "list_requests",
            description: "List requests inside a collection, optionally filtered by folder_id.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "Collection UUID." },
                    "folder_id": { "type": "string", "description": "Optional folder UUID filter." }
                },
                "required": ["collection_id"]
            }),
        },
        McpToolDefinition {
            name: "get_request",
            description: "Get full details of a saved request by UUID with sensitive headers, query parameters, and auth secrets redacted.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Request UUID." }
                },
                "required": ["request_id"]
            }),
        },
        McpToolDefinition {
            name: "list_environments",
            description: "List environments in a workspace (variable metadata only, never raw secret values).",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string", "description": "Optional workspace UUID." }
                }
            }),
        },
        McpToolDefinition {
            name: "get_environment",
            description: "Get environment details by UUID with all secret variable values redacted.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "environment_id": { "type": "string", "description": "Environment UUID." }
                },
                "required": ["environment_id"]
            }),
        },
        McpToolDefinition {
            name: "search_history",
            description: "Search request execution history in a workspace with sensitive values redacted.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string", "description": "Optional workspace UUID." },
                    "query": { "type": "string", "description": "Case-insensitive substring matched against request name or URL." },
                    "method": { "type": "string", "description": "Optional HTTP method filter." },
                    "status_code": { "type": "integer", "description": "Optional HTTP status code filter." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            }),
        },
        McpToolDefinition {
            name: "get_request_history",
            description: "Get recent execution history entries for a specific saved request UUID (redacted).",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Request UUID." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                },
                "required": ["request_id"]
            }),
        },
        // --- Create / Edit / Organize (10 tools) ---
        McpToolDefinition {
            name: "create_folder",
            description: "Create a new folder inside a collection (optionally nested under parent_folder_id; always creates a new UUID).",
            required_permission: McpPermission::Create,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "Target collection UUID." },
                    "parent_folder_id": { "type": ["string", "null"], "description": "Optional parent folder UUID, or null for collection root." },
                    "name": { "type": "string", "description": "Folder name." },
                    "description": { "type": "string", "description": "Optional folder description." }
                },
                "required": ["collection_id", "name"]
            }),
        },
        McpToolDefinition {
            name: "update_folder",
            description: "Rename or update description of an existing folder identified strictly by UUID.",
            required_permission: McpPermission::Edit,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "folder_id": { "type": "string", "description": "Folder UUID." },
                    "name": { "type": "string", "description": "New folder name." },
                    "description": { "type": "string", "description": "New folder description." }
                },
                "required": ["folder_id"]
            }),
        },
        McpToolDefinition {
            name: "move_folder",
            description: "Transactionally move a folder (including all nested subfolders and requests) to another parent folder or collection with cycle protection.",
            required_permission: McpPermission::Edit,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "folder_id": { "type": "string", "description": "Folder UUID." },
                    "target_collection_id": { "type": "string", "description": "Destination collection UUID." },
                    "target_parent_folder_id": { "type": ["string", "null"], "description": "Destination parent folder UUID, or null for collection root." },
                    "insert_index": { "type": "integer", "minimum": 0 }
                },
                "required": ["folder_id", "target_collection_id"]
            }),
        },
        McpToolDefinition {
            name: "delete_folder",
            description: "Delete a folder (and cascade-delete its nested subfolders and requests) by UUID. Requires Delete permission and explicit confirmed=true.",
            required_permission: McpPermission::Delete,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "folder_id": { "type": "string", "description": "Folder UUID." },
                    "confirmed": { "type": "boolean", "description": "Must be true after explicit user confirmation." }
                },
                "required": ["folder_id"]
            }),
        },
        McpToolDefinition {
            name: "create_request",
            description: "Create a new saved request in a collection (always creates a new UUID; never overwrites duplicate names).",
            required_permission: McpPermission::Create,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "Target collection UUID." },
                    "folder_id": { "type": "string", "description": "Optional target folder UUID." },
                    "name": { "type": "string", "description": "Request name." },
                    "method": { "type": "string", "description": "HTTP method (GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS)." },
                    "url": { "type": "string", "description": "Target URL (may contain {{variables}})." },
                    "description": { "type": "string" },
                    "params": { "type": "array", "items": kv_item_schema },
                    "headers": { "type": "array", "items": kv_item_schema },
                    "body": body_schema
                },
                "required": ["collection_id", "name", "method", "url"]
            }),
        },
        McpToolDefinition {
            name: "create_request_from_curl",
            description: "Safely parse a cURL command as data (never executes shell commands) and save it as a new request UUID without overwriting duplicate names.",
            required_permission: McpPermission::Create,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "Target collection UUID." },
                    "folder_id": { "type": "string", "description": "Optional target folder UUID." },
                    "curl": { "type": "string", "description": "Raw cURL command text." },
                    "name": { "type": "string", "description": "Optional custom request name." },
                    "save_as_draft_if_incomplete": { "type": "boolean", "description": "Save a draft request with warnings if parsing fails." }
                },
                "required": ["collection_id", "curl"]
            }),
        },
        McpToolDefinition {
            name: "update_request",
            description: "Update an existing request identified strictly by UUID and return a summary of changed fields.",
            required_permission: McpPermission::Edit,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Request UUID." },
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "method": { "type": "string" },
                    "url": { "type": "string" },
                    "params": { "type": "array", "items": kv_item_schema },
                    "headers": { "type": "array", "items": kv_item_schema },
                    "body": body_schema
                },
                "required": ["request_id"]
            }),
        },
        McpToolDefinition {
            name: "duplicate_request",
            description: "Duplicate an existing saved request with a new UUID.",
            required_permission: McpPermission::Create,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Source request UUID." },
                    "new_name": { "type": "string", "description": "Optional name for the duplicated request." }
                },
                "required": ["request_id"]
            }),
        },
        McpToolDefinition {
            name: "move_request",
            description: "Transactionally move a request into another folder or collection.",
            required_permission: McpPermission::Edit,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Request UUID." },
                    "target_collection_id": { "type": "string", "description": "Destination collection UUID." },
                    "target_folder_id": { "type": ["string", "null"], "description": "Destination folder UUID, or null for collection root." },
                    "insert_index": { "type": "integer", "minimum": 0 }
                },
                "required": ["request_id", "target_collection_id"]
            }),
        },
        McpToolDefinition {
            name: "delete_request",
            description: "Delete a saved request by UUID. Requires Delete permission and explicit confirmed=true.",
            required_permission: McpPermission::Delete,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Request UUID." },
                    "confirmed": { "type": "boolean", "description": "Must be true after explicit user confirmation." }
                },
                "required": ["request_id"]
            }),
        },
        // --- Execution (4 tools) ---
        McpToolDefinition {
            name: "send_request",
            description: "Execute a saved request using Ruvia's HTTP engine, resolving secrets internally without exposing them to the AI client.",
            required_permission: McpPermission::Execute,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "request_id": { "type": "string", "description": "Request UUID." },
                    "environment_id": { "type": "string", "description": "Optional environment UUID override." },
                    "execution_id": { "type": "string", "description": "Optional caller-supplied execution ID for cancellation." },
                    "timeout_ms": { "type": "integer", "minimum": 100, "maximum": 300000 },
                    "confirmed": { "type": "boolean", "description": "Set true after user confirms execution when required by policy." }
                },
                "required": ["request_id"]
            }),
        },
        McpToolDefinition {
            name: "send_raw_request",
            description: "Execute an ephemeral HTTP request without saving it to any collection.",
            required_permission: McpPermission::Execute,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "method": { "type": "string" },
                    "url": { "type": "string" },
                    "params": { "type": "array", "items": kv_item_schema },
                    "headers": { "type": "array", "items": kv_item_schema },
                    "body": body_schema,
                    "environment_id": { "type": "string" },
                    "execution_id": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 100, "maximum": 300000 },
                    "confirmed": { "type": "boolean" }
                },
                "required": ["method", "url"]
            }),
        },
        McpToolDefinition {
            name: "run_collection",
            description: "Execute all requests in a collection sequentially and return redacted results and assertion summaries.",
            required_permission: McpPermission::Execute,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "collection_id": { "type": "string", "description": "Collection UUID." },
                    "environment_id": { "type": "string" },
                    "execution_id": { "type": "string" },
                    "delay_ms": { "type": "integer", "minimum": 0, "maximum": 5000 },
                    "confirmed": { "type": "boolean" }
                },
                "required": ["collection_id"]
            }),
        },
        McpToolDefinition {
            name: "cancel_execution",
            description: "Cancel an active in-flight MCP HTTP or Flow execution by execution_id.",
            required_permission: McpPermission::Execute,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "execution_id": { "type": "string", "description": "Execution ID returned or supplied when starting a request or flow." }
                },
                "required": ["execution_id"]
            }),
        },
        // --- Request Flow Builder Management & Execution (9 tools) ---
        McpToolDefinition {
            name: "list_flows",
            description: "List all Request Flows in a workspace with node/edge counts and latest run status.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string", "description": "Optional workspace UUID." }
                }
            }),
        },
        McpToolDefinition {
            name: "get_flow",
            description: "Get full configuration of a Request Flow (nodes, edges, assertions, settings, validation, and redacted variables).",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "flow_id": { "type": "string", "description": "Flow UUID." }
                },
                "required": ["flow_id"]
            }),
        },
        McpToolDefinition {
            name: "create_flow",
            description: "Create a new Request Flow in a workspace. Scaffolds Start -> End if nodes are omitted, or persists supplied nodes, edges, variables, assertions, and settings.",
            required_permission: McpPermission::Create,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string", "description": "Optional workspace UUID." },
                    "name": { "type": "string", "description": "Flow name." },
                    "description": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "nodes": { "type": "array", "description": "Optional array of FlowNode objects (Start, Request, Condition, End)." },
                    "edges": { "type": "array", "description": "Optional array of FlowEdge objects ({id?, source_node_id, source_port, target_node_id})." },
                    "variables": { "type": "array", "description": "Optional array of FlowVariable definitions." },
                    "assertions": { "type": "array", "description": "Optional array of FlowAssertionRule definitions." },
                    "settings": { "type": "object", "description": "Optional FlowExecutionSettings." }
                },
                "required": ["name"]
            }),
        },
        McpToolDefinition {
            name: "update_flow",
            description: "Update an existing Request Flow's metadata, nodes, edges, variables (preserving existing secrets if redacted/omitted), assertions, or settings, and return its graph validation report.",
            required_permission: McpPermission::Edit,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "flow_id": { "type": "string", "description": "Flow UUID." },
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "nodes": { "type": "array" },
                    "edges": { "type": "array" },
                    "variables": { "type": "array" },
                    "assertions": { "type": "array" },
                    "settings": { "type": "object" }
                },
                "required": ["flow_id"]
            }),
        },
        McpToolDefinition {
            name: "delete_flow",
            description: "Delete a Request Flow and its run history. Always requires confirmed=true.",
            required_permission: McpPermission::Delete,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "flow_id": { "type": "string", "description": "Flow UUID." },
                    "confirmed": { "type": "boolean", "description": "Must be true after explicit user confirmation." }
                },
                "required": ["flow_id"]
            }),
        },
        McpToolDefinition {
            name: "validate_flow",
            description: "Validate a saved Request Flow's graph (Start/End presence, cycle detection, branches, unreachable nodes, and request references) without executing it.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "flow_id": { "type": "string", "description": "Flow UUID." }
                },
                "required": ["flow_id"]
            }),
        },
        McpToolDefinition {
            name: "run_flow",
            description: "Execute a saved Request Flow sequentially with variable interpolation, output extraction, conditional branching, assertions, network guard, and secret redaction.",
            required_permission: McpPermission::Execute,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "flow_id": { "type": "string", "description": "Flow UUID." },
                    "environment_id": { "type": "string", "description": "Optional environment UUID override." },
                    "runtime_inputs": { "type": "object", "description": "Optional key->string map of ephemeral flow runtime inputs." },
                    "execution_id": { "type": "string", "description": "Optional caller-supplied execution ID for cancellation via cancel_execution." },
                    "confirmed": { "type": "boolean", "description": "Set true after user confirms execution when required by policy or Production guard." }
                },
                "required": ["flow_id"]
            }),
        },
        McpToolDefinition {
            name: "list_flow_runs",
            description: "List persisted execution history summaries for a Request Flow.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "flow_id": { "type": "string", "description": "Flow UUID." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "required": ["flow_id"]
            }),
        },
        McpToolDefinition {
            name: "get_flow_run",
            description: "Get full redacted execution details (per-node results, assertions, console, logs, runtime variables) for a persisted flow run_id.",
            required_permission: McpPermission::Read,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "run_id": { "type": "string", "description": "Flow run UUID." }
                },
                "required": ["run_id"]
            }),
        },
    ]
}
