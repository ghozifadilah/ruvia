use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::core::collection::{Collection, CollectionTree, Folder};
use crate::core::environment::Variable;
use crate::core::import_export::{ImportBundle, ImportFormat, ImportOptions};
use crate::core::request::{ApiRequest, HttpMethod, KeyValuePair, RequestBody};
use crate::errors::AppError;

pub fn import_openapi(content: &str, options: &ImportOptions) -> Result<ImportBundle, AppError> {
    let trimmed = content.trim_start_matches('\u{feff}').trim_start();
    let root: Value = if trimmed.starts_with('{') {
        serde_json::from_str(trimmed)
            .map_err(|e| AppError::CorruptImport(format!("invalid OpenAPI JSON: {e}")))?
    } else {
        serde_yaml::from_str(trimmed)
            .map_err(|e| AppError::CorruptImport(format!("invalid OpenAPI YAML: {e}")))?
    };

    let info = root.get("info").and_then(Value::as_object);
    let title = info
        .and_then(|i| i.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("OpenAPI Spec");
    let col_name = options
        .collection_name_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(title);

    let mut collection = Collection::new(&options.target_workspace_id, col_name);
    collection.description = info
        .and_then(|i| i.get("description"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let server_url = root
        .get("servers")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|s| s.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("https://api.example.com");
    collection
        .variables
        .push(Variable::new("base_url", server_url.trim_end_matches('/')));

    let mut folders = Vec::new();
    let mut tag_to_folder: BTreeMap<String, String> = BTreeMap::new();
    let mut requests = Vec::new();
    let mut warnings = Vec::new();

    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        let mut order = 0i32;
        for (path, path_item) in paths {
            let Some(methods_obj) = path_item.as_object() else {
                continue;
            };
            for (method_key, op) in methods_obj {
                let lower = method_key.to_ascii_lowercase();
                if !matches!(
                    lower.as_str(),
                    "get" | "post" | "put" | "patch" | "delete" | "head" | "options"
                ) {
                    continue;
                }
                let method = HttpMethod::parse(&lower);
                let name = op
                    .get("summary")
                    .or_else(|| op.get("operationId"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("{method} {path}"));

                let folder_id = op
                    .get("tags")
                    .and_then(Value::as_array)
                    .and_then(|t| t.first())
                    .and_then(Value::as_str)
                    .map(|tag| {
                        tag_to_folder
                            .entry(tag.to_string())
                            .or_insert_with(|| {
                                let mut f = Folder::new(&collection.id, None, tag);
                                f.sort_order = folders.len() as i32;
                                let id = f.id.clone();
                                folders.push(f);
                                id
                            })
                            .clone()
                    });

                let mut params = Vec::new();
                let mut headers = Vec::new();
                if let Some(op_params) = op.get("parameters").and_then(Value::as_array) {
                    for p in op_params {
                        let pname = p.get("name").and_then(Value::as_str).unwrap_or("");
                        let loc = p.get("in").and_then(Value::as_str).unwrap_or("");
                        let example = p
                            .get("example")
                            .map(|e| e.to_string().trim_matches('"').to_string())
                            .unwrap_or_default();
                        let mut kv = KeyValuePair::new(pname, example);
                        kv.description = p
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if loc == "query" {
                            params.push(kv);
                        } else if loc == "header" {
                            headers.push(kv);
                        }
                    }
                }

                let body = op
                    .get("requestBody")
                    .and_then(|rb| rb.get("content"))
                    .and_then(Value::as_object)
                    .and_then(|content_map| {
                        content_map.get("application/json").map(|media| {
                            let example = media
                                .get("example")
                                .cloned()
                                .or_else(|| media.get("schema").and_then(example_from_schema))
                                .unwrap_or_else(|| json!({}));
                            RequestBody::Json(
                                serde_json::to_string_pretty(&example)
                                    .unwrap_or_else(|_| "{}".to_string()),
                            )
                        })
                    })
                    .unwrap_or(RequestBody::None);

                let full_url = format!("{{{{base_url}}}}{path}");
                let mut req = ApiRequest::new(name, method, full_url);
                req.collection_id = Some(collection.id.clone());
                req.folder_id = folder_id;
                req.description = op
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                req.params = params;
                req.headers = headers;
                req.body = body;
                req.sort_order = order;
                order += 1;
                requests.push(req);
            }
        }
    } else {
        warnings.push("OpenAPI document has no 'paths' object.".to_string());
    }

    let summary = format!(
        "{} endpoint(s) across {} tag folder(s) from '{}'",
        requests.len(),
        folders.len(),
        collection.name
    );

    Ok(ImportBundle {
        collections: vec![CollectionTree {
            collection,
            folders,
            requests,
        }],
        environments: Vec::new(),
        warnings,
        detected_format: ImportFormat::OpenApi,
        source_summary: summary,
    })
}

fn example_from_schema(schema: &Value) -> Option<Value> {
    if let Some(ex) = schema.get("example") {
        return Some(ex.clone());
    }
    match schema.get("type").and_then(Value::as_str)? {
        "object" => {
            let mut obj = Map::new();
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                for (k, v) in props {
                    obj.insert(
                        k.clone(),
                        example_from_schema(v).unwrap_or(Value::String(String::new())),
                    );
                }
            }
            Some(Value::Object(obj))
        }
        "array" => {
            let item = schema
                .get("items")
                .and_then(example_from_schema)
                .unwrap_or(Value::Null);
            Some(Value::Array(vec![item]))
        }
        "integer" | "number" => Some(json!(0)),
        "boolean" => Some(json!(false)),
        _ => Some(json!("")),
    }
}

pub fn export_openapi_value(tree: &CollectionTree) -> Value {
    let mut paths: Map<String, Value> = Map::new();
    let folder_names: BTreeMap<&str, &str> = tree
        .folders
        .iter()
        .map(|f| (f.id.as_str(), f.name.as_str()))
        .collect();

    for req in &tree.requests {
        let path_key = if let Ok(parsed) = url::Url::parse(&req.url) {
            parsed.path().to_string()
        } else if let Some(rest) = req.url.strip_prefix("{{base_url}}") {
            if rest.is_empty() {
                "/".to_string()
            } else {
                rest.to_string()
            }
        } else if req.url.starts_with('/') {
            req.url.clone()
        } else {
            format!("/{}", req.name.to_lowercase().replace(' ', "-"))
        };

        let mut params = Vec::new();
        for p in req.params.iter().filter(|p| !p.key.is_empty()) {
            params.push(json!({
                "name": p.key,
                "in": "query",
                "description": p.description,
                "schema": { "type": "string" },
                "example": p.value,
            }));
        }
        for h in req.headers.iter().filter(|h| !h.key.is_empty()) {
            params.push(json!({
                "name": h.key,
                "in": "header",
                "description": h.description,
                "schema": { "type": "string" },
                "example": h.value,
            }));
        }

        let mut op = json!({
            "summary": req.name,
            "description": req.description,
            "parameters": params,
            "responses": { "200": { "description": "OK" } }
        });
        if let Some(tag) = req
            .folder_id
            .as_deref()
            .and_then(|id| folder_names.get(id))
            .copied()
        {
            op["tags"] = json!([tag]);
        }
        if let RequestBody::Json(raw) = &req.body {
            let example: Value = serde_json::from_str(raw).unwrap_or_else(|_| json!(raw));
            op["requestBody"] = json!({
                "content": {
                    "application/json": { "example": example }
                }
            });
        }

        let method_key = req.method.as_str().to_ascii_lowercase();
        let entry = paths
            .entry(path_key)
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(obj) = entry.as_object_mut() {
            obj.insert(method_key, op);
        }
    }

    let base_url = tree
        .collection
        .variables
        .iter()
        .find(|v| v.key == "base_url")
        .map(|v| v.effective_value().to_string())
        .unwrap_or_else(|| "https://api.example.com".to_string());

    json!({
        "openapi": "3.0.3",
        "info": {
            "title": tree.collection.name,
            "description": tree.collection.description,
            "version": "1.0.0"
        },
        "servers": [{ "url": base_url }],
        "paths": Value::Object(paths)
    })
}

pub fn export_openapi_json(tree: &CollectionTree) -> Result<String, AppError> {
    Ok(serde_json::to_string_pretty(&export_openapi_value(tree))?)
}

pub fn export_openapi_yaml(tree: &CollectionTree) -> Result<String, AppError> {
    serde_yaml::to_string(&export_openapi_value(tree))
        .map_err(|e| AppError::Io(format!("YAML serialization failed: {e}")))
}
