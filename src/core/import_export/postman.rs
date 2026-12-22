use serde_json::{json, Value};

use crate::core::collection::{Collection, CollectionTree, Folder};
use crate::core::environment::{Environment, Variable};
use crate::core::import_export::{ImportBundle, ImportFormat, ImportOptions};
use crate::core::request::{
    parse_query_params_from_url, ApiKeyLocation, ApiRequest, AuthConfig, HttpMethod, KeyValuePair,
    MultipartField, RequestBody,
};
use crate::errors::AppError;

pub fn import_postman_collection(
    content: &str,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    let root: Value = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|e| AppError::CorruptImport(format!("invalid Postman JSON: {e}")))?;

    let info = root
        .get("info")
        .ok_or_else(|| AppError::CorruptImport("missing Postman 'info' object".to_string()))?;

    let raw_name = info
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Postman Collection");
    let name = options
        .collection_name_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_name);

    let mut collection = Collection::new(&options.target_workspace_id, name);
    collection.description = info
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    if let Some(vars) = root.get("variable").and_then(Value::as_array) {
        for v in vars {
            if let Some(key) = v.get("key").and_then(Value::as_str) {
                let val = v.get("value").and_then(Value::as_str).unwrap_or("");
                let mut var = Variable::new(key, val);
                var.enabled = !v.get("disabled").and_then(Value::as_bool).unwrap_or(false);
                var.is_secret = v.get("type").and_then(Value::as_str) == Some("secret");
                collection.variables.push(var);
            }
        }
    }
    collection.default_auth = root.get("auth").and_then(parse_postman_auth);

    let mut folders = Vec::new();
    let mut requests = Vec::new();
    let mut warnings = Vec::new();

    if let Some(items) = root.get("item").and_then(Value::as_array) {
        parse_items(
            items,
            &collection.id,
            None,
            &mut folders,
            &mut requests,
            &mut warnings,
        );
    }

    let summary = format!(
        "{} request(s), {} folder(s) from Postman Collection '{}'",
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
        detected_format: ImportFormat::PostmanCollectionV21,
        source_summary: summary,
    })
}

fn parse_items(
    items: &[Value],
    collection_id: &str,
    parent_folder_id: Option<&str>,
    folders: &mut Vec<Folder>,
    requests: &mut Vec<ApiRequest>,
    warnings: &mut Vec<String>,
) {
    for (idx, item) in items.iter().enumerate() {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Untitled");

        if let Some(children) = item.get("item").and_then(Value::as_array) {
            let mut folder =
                Folder::new(collection_id, parent_folder_id.map(ToOwned::to_owned), name);
            folder.sort_order = idx as i32;
            folder.description = item
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let fid = folder.id.clone();
            folders.push(folder);
            parse_items(
                children,
                collection_id,
                Some(&fid),
                folders,
                requests,
                warnings,
            );
            continue;
        }

        if let Some(req_obj) = item.get("request") {
            let method_str = req_obj
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET");
            let method = HttpMethod::parse(method_str);

            let (url, mut params) = parse_postman_url(req_obj.get("url"));
            if params.is_empty() {
                let (_, inline) = parse_query_params_from_url(&url);
                params = inline;
            }
            let (base_url, _) = parse_query_params_from_url(&url);

            let headers: Vec<KeyValuePair> = req_obj
                .get("header")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|h| {
                            let key = h.get("key").and_then(Value::as_str)?;
                            let val = h.get("value").and_then(Value::as_str).unwrap_or("");
                            let mut kv = KeyValuePair::new(key, val);
                            kv.description = h
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            kv.enabled =
                                !h.get("disabled").and_then(Value::as_bool).unwrap_or(false);
                            Some(kv)
                        })
                        .collect()
                })
                .unwrap_or_default();

            let body = parse_postman_body(req_obj.get("body"), &headers);
            let auth = req_obj
                .get("auth")
                .and_then(parse_postman_auth)
                .unwrap_or(AuthConfig::None);

            if item.get("event").is_some() {
                warnings.push(format!(
                    "Request '{name}' contains Postman JS scripts; scripts were not imported for security."
                ));
            }

            let mut req = ApiRequest::new(name, method, base_url);
            req.collection_id = Some(collection_id.to_string());
            req.folder_id = parent_folder_id.map(ToOwned::to_owned);
            req.description = req_obj
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            req.params = params;
            req.headers = headers;
            req.body = body;
            req.auth = auth;
            req.sort_order = idx as i32;
            requests.push(req);
        }
    }
}

fn parse_postman_url(url_val: Option<&Value>) -> (String, Vec<KeyValuePair>) {
    let Some(v) = url_val else {
        return (String::new(), Vec::new());
    };
    if let Some(s) = v.as_str() {
        return parse_query_params_from_url(s);
    }
    let raw = v.get("raw").and_then(Value::as_str).unwrap_or("");
    let params = v
        .get("query")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|q| {
                    let key = q.get("key").and_then(Value::as_str)?;
                    let val = q.get("value").and_then(Value::as_str).unwrap_or("");
                    let mut kv = KeyValuePair::new(key, val);
                    kv.description = q
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    kv.enabled = !q.get("disabled").and_then(Value::as_bool).unwrap_or(false);
                    Some(kv)
                })
                .collect()
        })
        .unwrap_or_default();
    (raw.to_string(), params)
}

fn parse_postman_body(body_val: Option<&Value>, headers: &[KeyValuePair]) -> RequestBody {
    let Some(b) = body_val else {
        return RequestBody::None;
    };
    let mode = b.get("mode").and_then(Value::as_str).unwrap_or("");
    match mode {
        "raw" => {
            let raw = b
                .get("raw")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let lang = b
                .get("options")
                .and_then(|o| o.get("raw"))
                .and_then(|r| r.get("language"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let ct = headers
                .iter()
                .find(|h| h.key.eq_ignore_ascii_case("content-type"))
                .map(|h| h.value.to_ascii_lowercase())
                .unwrap_or_default();

            if lang == "json" || ct.contains("json") {
                RequestBody::Json(raw)
            } else if lang == "xml" || ct.contains("xml") {
                RequestBody::Xml(raw)
            } else if lang == "html" || ct.contains("html") {
                RequestBody::Html(raw)
            } else {
                RequestBody::Text(raw)
            }
        }
        "urlencoded" => {
            let pairs = b
                .get("urlencoded")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            let key = p.get("key").and_then(Value::as_str)?;
                            let val = p.get("value").and_then(Value::as_str).unwrap_or("");
                            let mut kv = KeyValuePair::new(key, val);
                            kv.enabled =
                                !p.get("disabled").and_then(Value::as_bool).unwrap_or(false);
                            Some(kv)
                        })
                        .collect()
                })
                .unwrap_or_default();
            RequestBody::FormUrlEncoded(pairs)
        }
        "formdata" => {
            let fields = b
                .get("formdata")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|f| {
                            let key = f.get("key").and_then(Value::as_str)?;
                            let ftype = f.get("type").and_then(Value::as_str).unwrap_or("text");
                            let enabled =
                                !f.get("disabled").and_then(Value::as_bool).unwrap_or(false);
                            let mut field = if ftype == "file" {
                                let src = f
                                    .get("src")
                                    .and_then(|s| {
                                        s.as_str().or_else(|| {
                                            s.as_array()
                                                .and_then(|a| a.first())
                                                .and_then(Value::as_str)
                                        })
                                    })
                                    .unwrap_or("");
                                MultipartField::file(key, src)
                            } else {
                                let val = f.get("value").and_then(Value::as_str).unwrap_or("");
                                MultipartField::text(key, val)
                            };
                            field.enabled = enabled;
                            Some(field)
                        })
                        .collect()
                })
                .unwrap_or_default();
            RequestBody::Multipart(fields)
        }
        "file" => {
            let path = b
                .get("file")
                .and_then(|f| f.get("src"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            RequestBody::BinaryFile {
                path,
                content_type: None,
            }
        }
        _ => RequestBody::None,
    }
}

fn parse_postman_auth(auth_val: &Value) -> Option<AuthConfig> {
    let auth_type = auth_val.get("type").and_then(Value::as_str)?;
    let field = |name: &str| -> String {
        auth_val
            .get(auth_type)
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|entry| entry.get("key").and_then(Value::as_str) == Some(name))
            })
            .and_then(|entry| entry.get("value"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    match auth_type {
        "noauth" => Some(AuthConfig::None),
        "bearer" => Some(AuthConfig::Bearer {
            token: field("token"),
        }),
        "basic" => Some(AuthConfig::Basic {
            username: field("username"),
            password: field("password"),
        }),
        "apikey" => {
            let loc = if field("in").eq_ignore_ascii_case("query") {
                ApiKeyLocation::Query
            } else {
                ApiKeyLocation::Header
            };
            Some(AuthConfig::ApiKey {
                key: field("key"),
                value: field("value"),
                location: loc,
            })
        }
        _ => None,
    }
}

pub fn import_postman_environment(
    content: &str,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    let root: Value = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|e| AppError::CorruptImport(format!("invalid Postman environment JSON: {e}")))?;
    let name = root
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Imported Environment");
    let mut env = Environment::new(&options.target_workspace_id, name);

    if let Some(values) = root.get("values").and_then(Value::as_array) {
        for v in values {
            if let Some(key) = v.get("key").and_then(Value::as_str) {
                let val = v.get("value").and_then(Value::as_str).unwrap_or("");
                let mut var = Variable::new(key, val);
                var.enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                var.is_secret = v.get("type").and_then(Value::as_str) == Some("secret");
                env.variables.push(var);
            }
        }
    }

    let summary = format!(
        "Environment '{}' with {} variable(s)",
        env.name,
        env.variables.len()
    );
    Ok(ImportBundle {
        collections: Vec::new(),
        environments: vec![env],
        warnings: Vec::new(),
        detected_format: ImportFormat::PostmanEnvironment,
        source_summary: summary,
    })
}

pub fn export_postman_collection(tree: &CollectionTree) -> Result<String, AppError> {
    let items = build_postman_items(tree, None);
    let vars: Vec<Value> = tree
        .collection
        .variables
        .iter()
        .map(|v| {
            json!({
                "key": v.key,
                "value": v.effective_value(),
                "type": if v.is_secret { "secret" } else { "default" },
                "disabled": !v.enabled,
            })
        })
        .collect();

    let doc = json!({
        "info": {
            "_postman_id": tree.collection.id,
            "name": tree.collection.name,
            "description": tree.collection.description,
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": items,
        "variable": vars,
        "auth": tree.collection.default_auth.as_ref().and_then(encode_postman_auth),
    });
    Ok(serde_json::to_string_pretty(&doc)?)
}

fn build_postman_items(tree: &CollectionTree, parent_folder_id: Option<&str>) -> Vec<Value> {
    let mut items = Vec::new();
    for folder in tree.child_folders(parent_folder_id) {
        items.push(json!({
            "name": folder.name,
            "description": folder.description,
            "item": build_postman_items(tree, Some(&folder.id)),
        }));
    }
    for req in tree.requests_in_folder(parent_folder_id) {
        let headers: Vec<Value> = req
            .headers
            .iter()
            .map(|h| {
                json!({
                    "key": h.key,
                    "value": h.value,
                    "description": h.description,
                    "disabled": !h.enabled,
                })
            })
            .collect();
        let query: Vec<Value> = req
            .params
            .iter()
            .map(|p| {
                json!({
                    "key": p.key,
                    "value": p.value,
                    "description": p.description,
                    "disabled": !p.enabled,
                })
            })
            .collect();
        let body = encode_postman_body(&req.body);
        let raw_url = crate::core::request::build_effective_url(&req.url, &req.params, true);

        let mut req_json = json!({
            "method": req.method.as_str(),
            "header": headers,
            "url": {
                "raw": raw_url,
                "query": query,
            },
            "description": req.description,
        });
        if let Some(b) = body {
            req_json["body"] = b;
        }
        if let Some(a) = encode_postman_auth(&req.auth) {
            req_json["auth"] = a;
        }
        items.push(json!({
            "name": req.name,
            "request": req_json,
        }));
    }
    items
}

fn encode_postman_body(body: &RequestBody) -> Option<Value> {
    match body {
        RequestBody::None => None,
        RequestBody::Json(text) => Some(json!({
            "mode": "raw",
            "raw": text,
            "options": { "raw": { "language": "json" } }
        })),
        RequestBody::Xml(text) => Some(json!({
            "mode": "raw",
            "raw": text,
            "options": { "raw": { "language": "xml" } }
        })),
        RequestBody::Html(text) => Some(json!({
            "mode": "raw",
            "raw": text,
            "options": { "raw": { "language": "html" } }
        })),
        RequestBody::Text(text) => Some(json!({
            "mode": "raw",
            "raw": text,
            "options": { "raw": { "language": "text" } }
        })),
        RequestBody::FormUrlEncoded(items) => Some(json!({
            "mode": "urlencoded",
            "urlencoded": items.iter().map(|i| json!({
                "key": i.key,
                "value": i.value,
                "disabled": !i.enabled,
            })).collect::<Vec<_>>()
        })),
        RequestBody::Multipart(items) => Some(json!({
            "mode": "formdata",
            "formdata": items.iter().map(|i| {
                if i.is_file {
                    json!({
                        "key": i.key,
                        "type": "file",
                        "src": i.file_path.as_deref().unwrap_or(""),
                        "disabled": !i.enabled,
                    })
                } else {
                    json!({
                        "key": i.key,
                        "type": "text",
                        "value": i.value,
                        "disabled": !i.enabled,
                    })
                }
            }).collect::<Vec<_>>()
        })),
        RequestBody::BinaryFile { path, .. } => Some(json!({
            "mode": "file",
            "file": { "src": path }
        })),
    }
}

fn encode_postman_auth(auth: &AuthConfig) -> Option<Value> {
    match auth {
        AuthConfig::None => None,
        AuthConfig::Bearer { token } => Some(json!({
            "type": "bearer",
            "bearer": [{ "key": "token", "value": token, "type": "string" }]
        })),
        AuthConfig::Basic { username, password } => Some(json!({
            "type": "basic",
            "basic": [
                { "key": "username", "value": username, "type": "string" },
                { "key": "password", "value": password, "type": "string" }
            ]
        })),
        AuthConfig::ApiKey {
            key,
            value,
            location,
        } => Some(json!({
            "type": "apikey",
            "apikey": [
                { "key": "key", "value": key, "type": "string" },
                { "key": "value", "value": value, "type": "string" },
                { "key": "in", "value": if *location == ApiKeyLocation::Query { "query" } else { "header" }, "type": "string" }
            ]
        })),
        AuthConfig::OAuth2 { access_token, .. } => Some(json!({
            "type": "bearer",
            "bearer": [{ "key": "token", "value": access_token, "type": "string" }]
        })),
        AuthConfig::CustomHeader { .. } => None,
    }
}

pub fn export_postman_environment(env: &Environment) -> Result<String, AppError> {
    let values: Vec<Value> = env
        .variables
        .iter()
        .map(|v| {
            json!({
                "key": v.key,
                "value": v.effective_value(),
                "type": if v.is_secret { "secret" } else { "default" },
                "enabled": v.enabled,
            })
        })
        .collect();
    let doc = json!({
        "id": env.id,
        "name": env.name,
        "values": values,
        "_postman_variable_scope": "environment",
    });
    Ok(serde_json::to_string_pretty(&doc)?)
}
