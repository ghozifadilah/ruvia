use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::core::flow::{EdgePort, Flow, FlowNodeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub severity: ValidationSeverity,
    pub node_id: Option<String>,
    pub edge_id: Option<String>,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FlowValidationReport {
    pub issues: Vec<ValidationIssue>,
}

impl FlowValidationReport {
    pub fn is_valid(&self) -> bool {
        !self
            .issues
            .iter()
            .any(|i| i.severity == ValidationSeverity::Error)
    }

    pub fn error_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == ValidationSeverity::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == ValidationSeverity::Warning)
            .count()
    }

    fn error(
        &mut self,
        code: impl Into<String>,
        node_id: Option<String>,
        edge_id: Option<String>,
        message: impl Into<String>,
    ) {
        self.issues.push(ValidationIssue {
            severity: ValidationSeverity::Error,
            node_id,
            edge_id,
            code: code.into(),
            message: message.into(),
        });
    }

    fn warning(
        &mut self,
        code: impl Into<String>,
        node_id: Option<String>,
        edge_id: Option<String>,
        message: impl Into<String>,
    ) {
        self.issues.push(ValidationIssue {
            severity: ValidationSeverity::Warning,
            node_id,
            edge_id,
            code: code.into(),
            message: message.into(),
        });
    }
}

/// Validate a candidate edge before adding it on the canvas or via MCP.
pub fn can_connect(
    flow: &Flow,
    source_node_id: &str,
    source_port: EdgePort,
    target_node_id: &str,
) -> Result<(), String> {
    if source_node_id == target_node_id {
        return Err("Cannot connect a node to itself (cycles are not supported).".to_string());
    }
    let Some(src) = flow.node(source_node_id) else {
        return Err("Source node does not exist.".to_string());
    };
    let Some(dst) = flow.node(target_node_id) else {
        return Err("Target node does not exist.".to_string());
    };

    if !dst.has_input_port() {
        return Err("Cannot connect an edge into the Start node.".to_string());
    }
    if !src.output_ports().contains(&source_port) {
        return Err(format!(
            "{} node '{}' does not have a '{}' output port.",
            src.kind_label(),
            src.name,
            source_port.label()
        ));
    }

    if flow.edges.iter().any(|e| {
        e.source_node_id == source_node_id
            && e.source_port == source_port
            && e.target_node_id == target_node_id
    }) {
        return Err("This connection already exists.".to_string());
    }

    // Sequential/branching MVP allows one outgoing edge per (source, port).
    if flow
        .edges
        .iter()
        .any(|e| e.source_node_id == source_node_id && e.source_port == source_port)
    {
        return Err(format!(
            "Output port '{}' on '{}' is already connected. Delete or reconnect the existing edge first.",
            source_port.label(),
            src.name
        ));
    }

    // Cycle check: would adding source -> target create a path from target back to source?
    if is_reachable_ignoring_missing(flow, target_node_id, source_node_id) {
        return Err(
            "Connection would create a cycle. Loops are not supported in this version.".to_string(),
        );
    }

    Ok(())
}

fn is_reachable_ignoring_missing(flow: &Flow, start: &str, goal: &str) -> bool {
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(start.to_string());
    while let Some(curr) = queue.pop_front() {
        if curr == goal {
            return true;
        }
        if !visited.insert(curr.clone()) {
            continue;
        }
        for edge in &flow.edges {
            if edge.source_node_id == curr {
                queue.push_back(edge.target_node_id.clone());
            }
        }
    }
    false
}

/// Perform full pre-execution graph & configuration validation on a flow.
pub fn validate_flow(flow: &Flow, known_request_ids: &HashSet<String>) -> FlowValidationReport {
    let mut report = FlowValidationReport::default();

    let node_map: HashMap<&str, &crate::core::flow::FlowNode> =
        flow.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

    // 1. Start and End node presence.
    let start_nodes: Vec<_> = flow
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, FlowNodeKind::Start))
        .collect();
    if start_nodes.is_empty() {
        report.error(
            "missing_start",
            None,
            None,
            "Flow is missing a Start node. Add a Start node to define the entry point.",
        );
    } else if start_nodes.len() > 1 {
        for extra in start_nodes.iter().skip(1) {
            report.error(
                "multiple_start",
                Some(extra.id.clone()),
                None,
                format!(
                    "Multiple Start nodes found ('{}'). A flow must have exactly one Start node.",
                    extra.name
                ),
            );
        }
    }

    let end_nodes: Vec<_> = flow
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, FlowNodeKind::End(_)))
        .collect();
    if end_nodes.is_empty() {
        report.error(
            "missing_end",
            None,
            None,
            "Flow is missing an End node. Add at least one End node to mark completion.",
        );
    }

    // 2. Edge validity & port cardinality.
    let mut outgoing_by_port: HashMap<(&str, EdgePort), Vec<&str>> = HashMap::new();
    let mut seen_triples: HashSet<(&str, EdgePort, &str)> = HashSet::new();
    for edge in &flow.edges {
        if edge.source_node_id == edge.target_node_id {
            report.error(
                "self_loop",
                Some(edge.source_node_id.clone()),
                Some(edge.id.clone()),
                "Self-loop edge detected; cycles are not supported.",
            );
            continue;
        }
        let Some(src) = node_map.get(edge.source_node_id.as_str()) else {
            report.error(
                "dangling_edge_source",
                None,
                Some(edge.id.clone()),
                format!(
                    "Edge references missing source node '{}'.",
                    edge.source_node_id
                ),
            );
            continue;
        };
        let Some(dst) = node_map.get(edge.target_node_id.as_str()) else {
            report.error(
                "dangling_edge_target",
                None,
                Some(edge.id.clone()),
                format!(
                    "Edge references missing target node '{}'.",
                    edge.target_node_id
                ),
            );
            continue;
        };
        if !dst.has_input_port() {
            report.error(
                "edge_into_start",
                Some(dst.id.clone()),
                Some(edge.id.clone()),
                "Edges cannot point into the Start node.",
            );
        }
        if !src.output_ports().contains(&edge.source_port) {
            report.error(
                "invalid_port",
                Some(src.id.clone()),
                Some(edge.id.clone()),
                format!(
                    "{} node '{}' does not support '{}' output port.",
                    src.kind_label(),
                    src.name,
                    edge.source_port.label()
                ),
            );
        }
        if !seen_triples.insert((
            edge.source_node_id.as_str(),
            edge.source_port,
            edge.target_node_id.as_str(),
        )) {
            report.error(
                "duplicate_edge",
                Some(src.id.clone()),
                Some(edge.id.clone()),
                format!(
                    "Duplicate connection from '{}' to '{}'.",
                    src.name, dst.name
                ),
            );
        }
        outgoing_by_port
            .entry((edge.source_node_id.as_str(), edge.source_port))
            .or_default()
            .push(edge.id.as_str());
    }

    for ((src_id, port), edge_ids) in &outgoing_by_port {
        if edge_ids.len() > 1 {
            let src_name = node_map
                .get(src_id)
                .map(|n| n.name.as_str())
                .unwrap_or(*src_id);
            report.error(
                "multiple_outgoing_edges",
                Some((*src_id).to_string()),
                edge_ids.get(1).map(|id| (*id).to_string()),
                format!(
                    "Node '{}' has {} outgoing edges on port '{}' (parallel branches are not supported yet).",
                    src_name,
                    edge_ids.len(),
                    port.label()
                ),
            );
        }
    }

    // 3. Cycle detection using 3-color DFS across all nodes.
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &flow.edges {
        if node_map.contains_key(edge.source_node_id.as_str())
            && node_map.contains_key(edge.target_node_id.as_str())
        {
            adj.entry(edge.source_node_id.as_str())
                .or_default()
                .push(edge.target_node_id.as_str());
        }
    }
    let mut color: HashMap<&str, u8> = HashMap::new(); // 0=white, 1=gray, 2=black
    let mut cycle_reported = false;
    for node in &flow.nodes {
        if color.get(node.id.as_str()).copied().unwrap_or(0) == 0 {
            if let Some(cycle_node) = dfs_find_cycle(node.id.as_str(), &adj, &mut color) {
                if !cycle_reported {
                    let cname = node_map
                        .get(cycle_node)
                        .map(|n| n.name.as_str())
                        .unwrap_or(cycle_node);
                    report.error(
                        "cycle_detected",
                        Some(cycle_node.to_string()),
                        None,
                        format!(
                            "Cycle detected involving node '{cname}'. Loops are not supported in this version."
                        ),
                    );
                    cycle_reported = true;
                }
            }
        }
    }

    // 4. Reachability from Start.
    let mut reachable: HashSet<&str> = HashSet::new();
    if let Some(start) = start_nodes.first() {
        let mut q = VecDeque::new();
        q.push_back(start.id.as_str());
        while let Some(curr) = q.pop_front() {
            if !reachable.insert(curr) {
                continue;
            }
            if let Some(neighbors) = adj.get(curr) {
                for next in neighbors {
                    q.push_back(*next);
                }
            }
        }
        if !outgoing_by_port.contains_key(&(start.id.as_str(), EdgePort::Out)) {
            report.error(
                "disconnected_start",
                Some(start.id.clone()),
                None,
                "Start node has no outgoing connection.",
            );
        }
    }

    // 5. Node-specific validation (requests, conditions, extractions, disconnected nodes).
    for node in &flow.nodes {
        if !start_nodes.is_empty() && !reachable.contains(node.id.as_str()) {
            report.warning(
                "unreachable_node",
                Some(node.id.clone()),
                None,
                format!(
                    "Node '{}' is disconnected or unreachable from Start.",
                    node.name
                ),
            );
        }

        match &node.kind {
            FlowNodeKind::Start => {}
            FlowNodeKind::End(_) => {}
            FlowNodeKind::Request(cfg) => {
                if node.enabled {
                    match cfg.request_id.as_deref().filter(|s| !s.trim().is_empty()) {
                        None if cfg.overrides.has_standalone_url() => {
                            // Standalone custom Flow-only request with explicit URL override is valid!
                        }
                        None => {
                            report.error(
                                "missing_request_ref",
                                Some(node.id.clone()),
                                None,
                                format!(
                                    "Request node '{}' is not linked to a saved Ruvia request and has no custom Flow URL.",
                                    node.name
                                ),
                            );
                        }
                        Some(req_id) if !known_request_ids.contains(req_id) => {
                            let fallback = if cfg.cached_request_name.is_empty() {
                                req_id
                            } else {
                                cfg.cached_request_name.as_str()
                            };
                            report.error(
                                "invalid_request_ref",
                                Some(node.id.clone()),
                                None,
                                format!(
                                    "Request node '{}' references missing or deleted request '{}'. Select another request in the Inspector.",
                                    node.name, fallback
                                ),
                            );
                        }
                        Some(_) => {}
                    }

                    for ext in cfg.extractions.iter().filter(|e| e.enabled) {
                        if ext.variable_name.trim().is_empty() {
                            report.error(
                                "empty_extraction_var",
                                Some(node.id.clone()),
                                None,
                                format!(
                                    "Request node '{}' has an output extraction with an empty variable name.",
                                    node.name
                                ),
                            );
                        }
                        if ext.source.needs_selector() && ext.selector.trim().is_empty() {
                            report.error(
                                "empty_extraction_selector",
                                Some(node.id.clone()),
                                None,
                                format!(
                                    "Request node '{}' extraction '{}' requires a {} selector.",
                                    node.name,
                                    ext.variable_name,
                                    ext.source.label()
                                ),
                            );
                        }
                    }
                }
                if !outgoing_by_port.contains_key(&(node.id.as_str(), EdgePort::Out)) {
                    report.warning(
                        "dangling_request_output",
                        Some(node.id.clone()),
                        None,
                        format!(
                            "Request node '{}' has no outgoing edge to a next node or End.",
                            node.name
                        ),
                    );
                }
            }
            FlowNodeKind::Condition(_) => {
                let has_true = outgoing_by_port.contains_key(&(node.id.as_str(), EdgePort::True));
                let has_false = outgoing_by_port.contains_key(&(node.id.as_str(), EdgePort::False));
                if !has_true && !has_false {
                    report.error(
                        "condition_missing_branches",
                        Some(node.id.clone()),
                        None,
                        format!(
                            "Condition node '{}' must connect at least one True or False branch.",
                            node.name
                        ),
                    );
                } else if !has_true || !has_false {
                    let missing = if !has_true { "True" } else { "False" };
                    report.warning(
                        "condition_partial_branch",
                        Some(node.id.clone()),
                        None,
                        format!(
                            "Condition node '{}' has no '{}' branch connected.",
                            node.name, missing
                        ),
                    );
                }
            }
        }
    }

    report
}

fn dfs_find_cycle<'a>(
    node: &'a str,
    adj: &HashMap<&'a str, Vec<&'a str>>,
    color: &mut HashMap<&'a str, u8>,
) -> Option<&'a str> {
    color.insert(node, 1);
    if let Some(neighbors) = adj.get(node) {
        for &next in neighbors {
            match color.get(next).copied().unwrap_or(0) {
                1 => return Some(next),
                0 => {
                    if let Some(found) = dfs_find_cycle(next, adj, color) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
    }
    color.insert(node, 2);
    None
}

/// Produce a compact primary path summary for the Flow Header, e.g. `Login -> Submit Workout -> Check Leaderboard`.
pub fn flow_path_summary(flow: &Flow) -> String {
    let Some(start) = flow.start_node() else {
        return "No Start node".to_string();
    };
    let mut parts = Vec::new();
    let mut visited = HashSet::new();
    let mut current_id = start.id.as_str();

    while visited.insert(current_id) {
        if let Some(node) = flow.node(current_id) {
            if !matches!(node.kind, FlowNodeKind::Start | FlowNodeKind::End(_)) {
                parts.push(node.name.clone());
            }
            // Prefer Out, then True, then False for summary preview.
            let next_edge = flow
                .edges
                .iter()
                .find(|e| e.source_node_id == current_id && e.source_port == EdgePort::Out)
                .or_else(|| {
                    flow.edges
                        .iter()
                        .find(|e| e.source_node_id == current_id && e.source_port == EdgePort::True)
                })
                .or_else(|| {
                    flow.edges.iter().find(|e| {
                        e.source_node_id == current_id && e.source_port == EdgePort::False
                    })
                });
            if let Some(edge) = next_edge {
                current_id = edge.target_node_id.as_str();
            } else {
                break;
            }
        } else {
            break;
        }
        if parts.len() >= 8 {
            parts.push("...".to_string());
            break;
        }
    }

    if parts.is_empty() {
        "Start -> End".to_string()
    } else {
        parts.join(" -> ")
    }
}

/// Arrange flow nodes into clean left-to-right columns by BFS depth from Start.
pub fn auto_layout_flow(flow: &mut Flow) {
    let mut depths: HashMap<String, usize> = HashMap::new();
    let mut queue = VecDeque::new();
    if let Some(start) = flow.start_node() {
        depths.insert(start.id.clone(), 0);
        queue.push_back(start.id.clone());
    }
    while let Some(curr) = queue.pop_front() {
        let d = depths.get(&curr).copied().unwrap_or(0);
        for edge in &flow.edges {
            if edge.source_node_id == curr {
                let next_d = d + 1;
                let entry = depths.entry(edge.target_node_id.clone()).or_insert(0);
                if next_d > *entry && next_d <= flow.nodes.len() {
                    *entry = next_d;
                    queue.push_back(edge.target_node_id.clone());
                }
            }
        }
    }

    let max_depth = depths.values().copied().max().unwrap_or(0);
    let mut col_counts: HashMap<usize, usize> = HashMap::new();
    for node in &mut flow.nodes {
        let col = depths.get(&node.id).copied().unwrap_or(max_depth + 1);
        let row = col_counts.entry(col).or_insert(0);
        let y = 80.0 + (*row as f32) * 145.0;
        let x = 60.0 + (col as f32) * 280.0;
        node.position = [x, y];
        *row += 1;
    }
}
