use loom_tracker::{TicketComment, TicketDetails};
use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use loom_core::models::Ticket;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct HulyConfig {
    pub base_url: String,
    pub workspace: String,
    pub token: String,
}

#[derive(Debug, Clone)]
pub struct HulyClient {
    http: reqwest::Client,
    cfg: HulyConfig,
}

#[derive(Debug, Deserialize)]
struct HulyServerConfig {
    #[serde(rename = "ACCOUNTS_URL")]
    accounts_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AccountRpcResponse {
    result: Option<WorkspaceLoginInfo>,
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct WorkspaceLoginInfo {
    endpoint: String,
    token: String,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(rename = "workspaceId", default)]
    workspace_id: Option<String>,
    #[serde(rename = "workspaceDataId", default)]
    workspace_data_id: Option<String>,
    #[serde(rename = "workspaceUrl", default)]
    workspace_url: Option<String>,
}

#[derive(Debug, Clone)]
struct WorkspaceSession {
    http_endpoint: String,
    workspace_id: String,
    workspace_url: String,
    token: String,
}

#[derive(Debug, Deserialize)]
struct HulyIssueItem {
    #[serde(alias = "_id", default)]
    id: String,
    #[serde(alias = "identifier", default)]
    key: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    space: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    priority: Option<i64>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(rename = "dueDate", default)]
    due_date: Option<i64>,
    #[serde(rename = "modifiedOn", default)]
    modified_on: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct HulyStatusItem {
    #[serde(alias = "_id")]
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
struct HulyTagItem {
    #[serde(rename = "attachedTo", default)]
    attached_to: String,
    #[serde(default)]
    title: String,
}

#[derive(Debug, Deserialize)]
struct HulyPersonItem {
    #[serde(alias = "_id", default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct HulyProjectItem {
    #[serde(alias = "_id", default)]
    id: String,
    #[serde(default)]
    identifier: String,
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct HulyChatMessage {
    #[serde(default)]
    message: String,
    #[serde(rename = "createdOn", default)]
    created_on: Option<i64>,
    #[serde(rename = "modifiedBy", default)]
    modified_by: Option<String>,
}

fn body_snippet(raw: &str) -> String {
    let compact: String = raw
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    let trimmed = compact.trim();
    if trimmed.len() > 160 {
        format!("{}...", &trimmed[..160])
    } else {
        trimmed.to_string()
    }
}

fn resolve_http_url(base_url: &str, target: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let trimmed = target.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("ws://") {
        format!("http://{rest}")
    } else if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        trimmed.to_string()
    } else if trimmed.starts_with('/') {
        format!("{base}{trimmed}")
    } else if trimmed.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{trimmed}")
    }
}

fn format_status(raw_status: Option<&str>, status_names: &HashMap<String, String>) -> String {
    match raw_status {
        Some(s) if !s.is_empty() => {
            if let Some(name) = status_names.get(s) {
                name.clone()
            } else if let Some(stripped) = s.strip_prefix("tracker:status:") {
                stripped.to_string()
            } else {
                s.to_string()
            }
        }
        _ => "Backlog".into(),
    }
}

fn format_priority(priority: Option<i64>) -> Option<String> {
    match priority {
        Some(1) => Some("Urgent".into()),
        Some(2) => Some("High".into()),
        Some(3) => Some("Medium".into()),
        Some(4) => Some("Low".into()),
        _ => None,
    }
}

fn format_person_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((last, first)) = trimmed.split_once(',') {
        let f = first.trim();
        let l = last.trim();
        if !f.is_empty() && !l.is_empty() {
            return format!("{f} {l}");
        }
    }
    trimmed.to_string()
}

fn looks_like_blob_ref(issue_id: &str, desc: &str) -> bool {
    let s = desc.trim();
    !s.is_empty()
        && !s.contains(char::is_whitespace)
        && (s.starts_with(&format!("{issue_id}-")) || s.contains("-description-"))
}

/// Converts Huly's ProseMirror/TipTap JSON document into readable text.
/// If `raw` is not a ProseMirror JSON object, returns it as-is.
pub fn render_prosemirror_or_plain(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if val.get("type").and_then(|t| t.as_str()) == Some("doc") {
            let mut out = String::new();
            render_pm_node(&val, &mut out, 0, None);
            return out.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn render_pm_node(node: &Value, out: &mut String, indent: usize, list_idx: Option<usize>) {
    let kind = node.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let children = node.get("content").and_then(|c| c.as_array());

    match kind {
        "doc" => {
            if let Some(items) = children {
                for (i, child) in items.iter().enumerate() {
                    if i > 0 && !out.ends_with("\n\n") {
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push('\n');
                    }
                    render_pm_node(child, out, indent, None);
                }
            }
        }
        "heading" => {
            let level = node
                .get("attrs")
                .and_then(|a| a.get("level"))
                .and_then(|l| l.as_u64())
                .unwrap_or(1)
                .clamp(1, 6) as usize;
            out.push_str(&"#".repeat(level));
            out.push(' ');
            if let Some(items) = children {
                for child in items {
                    render_pm_node(child, out, indent, None);
                }
            }
            out.push('\n');
        }
        "paragraph" => {
            if let Some(items) = children {
                for child in items {
                    render_pm_node(child, out, indent, None);
                }
            }
            out.push('\n');
        }
        "bulletList" => {
            if let Some(items) = children {
                for child in items {
                    render_pm_node(child, out, indent, Some(0));
                }
            }
        }
        "orderedList" => {
            if let Some(items) = children {
                for (i, child) in items.iter().enumerate() {
                    render_pm_node(child, out, indent, Some(i + 1));
                }
            }
        }
        "listItem" | "taskItem" => {
            out.push_str(&"  ".repeat(indent));
            match list_idx {
                Some(0) | None => out.push_str("• "),
                Some(n) => out.push_str(&format!("{n}. ")),
            }
            if let Some(items) = children {
                for (i, child) in items.iter().enumerate() {
                    if i > 0 && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    render_pm_node(child, out, indent + 1, None);
                }
            }
        }
        "codeBlock" => {
            out.push_str("```\n");
            if let Some(items) = children {
                for child in items {
                    render_pm_node(child, out, indent, None);
                }
            }
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("```\n");
        }
        "blockquote" => {
            let mut inner = String::new();
            if let Some(items) = children {
                for child in items {
                    render_pm_node(child, &mut inner, 0, None);
                }
            }
            for line in inner.trim().lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
        }
        "horizontalRule" => {
            out.push_str("---\n");
        }
        "hardBreak" => {
            out.push('\n');
        }
        "table" => {
            if let Some(rows) = children {
                for row in rows {
                    render_pm_node(row, out, indent, None);
                }
            }
        }
        "tableRow" => {
            if let Some(cells) = children {
                let mut parts = Vec::new();
                for cell in cells {
                    let mut cell_text = String::new();
                    render_pm_node(cell, &mut cell_text, 0, None);
                    parts.push(cell_text.trim().replace('\n', " "));
                }
                out.push_str("| ");
                out.push_str(&parts.join(" | "));
                out.push_str(" |\n");
            }
        }
        "text" => {
            let text = node.get("text").and_then(|t| t.as_str()).unwrap_or("");
            let mut href: Option<&str> = None;
            let mut is_code = false;
            if let Some(marks) = node.get("marks").and_then(|m| m.as_array()) {
                for m in marks {
                    match m.get("type").and_then(|t| t.as_str()) {
                        Some("code") => is_code = true,
                        Some("link") => {
                            href = m
                                .get("attrs")
                                .and_then(|a| a.get("href"))
                                .and_then(|h| h.as_str());
                        }
                        _ => {}
                    }
                }
            }
            if is_code {
                out.push('`');
                out.push_str(text);
                out.push('`');
            } else if let Some(url) = href {
                if url == text {
                    out.push_str(text);
                } else {
                    out.push_str(&format!("{text} ({url})"));
                }
            } else {
                out.push_str(text);
            }
        }
        _ => {
            if let Some(items) = children {
                for child in items {
                    render_pm_node(child, out, indent, None);
                }
            }
        }
    }
}

fn parse_find_all<T: for<'de> Deserialize<'de>>(raw: &str, context: &str) -> Result<Vec<T>> {
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| anyhow!("{context}: {e} (body: {})", body_snippet(raw)))?;
    let items_val = match val {
        Value::Array(_) => val,
        Value::Object(mut map) => map
            .remove("value")
            .ok_or_else(|| {
                anyhow!(
                    "{context}: missing 'value' field (body: {})",
                    body_snippet(raw)
                )
            })?,
        _ => bail!(
            "{context}: expected array or object (body: {})",
            body_snippet(raw)
        ),
    };
    serde_json::from_value(items_val)
        .map_err(|e| anyhow!("{context}: {e} (body: {})", body_snippet(raw)))
}

fn parse_account_rpc(
    raw: &str,
    base_url: &str,
    fallback_workspace: &str,
) -> Result<WorkspaceSession> {
    let resp: AccountRpcResponse = serde_json::from_str(raw).map_err(|e| {
        anyhow!(
            "parse huly selectWorkspace response: {e} (body: {})",
            body_snippet(raw)
        )
    })?;
    if let Some(err) = resp.error {
        bail!("huly selectWorkspace error: {err}");
    }
    let info = resp
        .result
        .ok_or_else(|| anyhow!("huly selectWorkspace returned no result"))?;
    let workspace_id = info
        .workspace
        .or(info.workspace_id)
        .or(info.workspace_data_id)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_workspace.to_string());
    let workspace_url = info
        .workspace_url
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_workspace.to_string());
    Ok(WorkspaceSession {
        http_endpoint: resolve_http_url(base_url, &info.endpoint),
        workspace_id,
        workspace_url,
        token: info.token,
    })
}

async fn read_checked_response(resp: reqwest::Response, label: &str) -> Result<String> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .with_context(|| format!("read {label} response body"))?;
    if !status.is_success() {
        bail!("{label}: HTTP {status} — {}", body_snippet(&text));
    }
    Ok(text)
}

impl HulyClient {
    pub fn new(mut cfg: HulyConfig) -> Self {
        cfg.base_url = cfg.base_url.trim().to_string();
        cfg.workspace = cfg.workspace.trim().to_string();
        let trimmed_tok = cfg.token.trim();
        cfg.token = trimmed_tok
            .strip_prefix("Bearer ")
            .or_else(|| trimmed_tok.strip_prefix("bearer "))
            .unwrap_or(trimmed_tok)
            .trim()
            .to_string();
        Self {
            http: reqwest::Client::new(),
            cfg,
        }
    }

    pub fn parse_issues_json(raw: &str, base_url: &str, workspace: &str) -> Result<Vec<Ticket>> {
        Self::parse_issues_with_lookups(
            raw,
            base_url,
            workspace,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
        )
    }

    fn parse_issues_with_lookups(
        raw: &str,
        base_url: &str,
        workspace: &str,
        status_names: &HashMap<String, String>,
        project_names: &HashMap<String, String>,
        person_names: &HashMap<String, String>,
        issue_labels: &HashMap<String, Vec<String>>,
    ) -> Result<Vec<Ticket>> {
        let items: Vec<HulyIssueItem> = parse_find_all(raw, "parse self-hosted huly issues")?;
        let now = Utc::now().timestamp();
        let trimmed_base = base_url.trim_end_matches('/');

        Ok(items
            .into_iter()
            .map(|item| {
                let key = if item.key.is_empty() {
                    item.id.clone()
                } else {
                    item.key.clone()
                };
                let url = item.url.unwrap_or_else(|| {
                    format!("{trimmed_base}/workbench/{workspace}/tracker/{key}")
                });
                let updated_at = item
                    .modified_on
                    .map(|ms| ms / 1000)
                    .filter(|&s| s > 0)
                    .unwrap_or(now);
                let description = match item.description {
                    Some(ref d) if looks_like_blob_ref(&item.id, d) => String::new(),
                    Some(d) => render_prosemirror_or_plain(&d),
                    None => String::new(),
                };
                let project = item
                    .space
                    .as_deref()
                    .and_then(|s| project_names.get(s).cloned())
                    .or_else(|| key.split_once('-').map(|(prefix, _)| prefix.to_string()));
                let priority = format_priority(item.priority);
                let assignee = item
                    .assignee
                    .as_deref()
                    .and_then(|pid| person_names.get(pid).cloned());
                let labels = issue_labels.get(&item.id).cloned().unwrap_or_default();
                Ticket {
                    id: format!("huly:{}", item.id),
                    provider: crate::HulyPlugin::ID.into(),
                    external_id: Some(item.id),
                    external_key: key,
                    title: item.title,
                    description,
                    status: format_status(item.status.as_deref(), status_names),
                    project,
                    priority,
                    assignee,
                    labels,
                    url: Some(url),
                    updated_at,
                    profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
                }
            })
            .collect())
    }

    async fn discover_accounts_url(&self) -> Result<String> {
        let base = self.cfg.base_url.trim_end_matches('/');
        let config_url = format!("{base}/config.json");
        let resp = self
            .http
            .get(&config_url)
            .send()
            .await
            .with_context(|| format!("fetch huly config from {config_url}"))?;
        let text = read_checked_response(resp, "fetch huly config.json").await?;
        let cfg: HulyServerConfig = serde_json::from_str(&text).map_err(|e| {
            anyhow!(
                "parse huly config.json: {e} (body: {})",
                body_snippet(&text)
            )
        })?;
        let accounts = cfg.accounts_url.as_deref().unwrap_or("/_accounts");
        Ok(resolve_http_url(base, accounts))
    }

    async fn select_workspace(&self) -> Result<WorkspaceSession> {
        let accounts_url = self.discover_accounts_url().await?;

        // Huly v0.7+ uses object params; older v0.6 uses positional array params.
        let v7_body = json!({
            "method": "selectWorkspace",
            "params": {
                "workspaceUrl": self.cfg.workspace,
                "kind": "external"
            }
        });
        let resp = self
            .http
            .post(&accounts_url)
            .bearer_auth(&self.cfg.token)
            .json(&v7_body)
            .send()
            .await
            .with_context(|| format!("call huly selectWorkspace at {accounts_url}"))?;
        let text = read_checked_response(resp, "huly selectWorkspace").await?;

        match parse_account_rpc(&text, &self.cfg.base_url, &self.cfg.workspace) {
            Ok(session) => Ok(session),
            Err(first_err) => {
                let legacy_body = json!({
                    "method": "selectWorkspace",
                    "params": [self.cfg.workspace]
                });
                let legacy_resp = self
                    .http
                    .post(&accounts_url)
                    .bearer_auth(&self.cfg.token)
                    .json(&legacy_body)
                    .send()
                    .await;
                if let Ok(r) = legacy_resp {
                    if let Ok(legacy_text) = read_checked_response(r, "huly selectWorkspace").await {
                        if let Ok(session) = parse_account_rpc(
                            &legacy_text,
                            &self.cfg.base_url,
                            &self.cfg.workspace,
                        ) {
                            return Ok(session);
                        }
                    }
                }
                Err(first_err)
            }
        }
    }

    async fn find_all_raw(
        &self,
        session: &WorkspaceSession,
        class: &str,
        query: Value,
        options: Value,
    ) -> Result<String> {
        let url = format!(
            "{}/api/v1/find-all/{}",
            session.http_endpoint, session.workspace_id
        );
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&session.token)
            .query(&[
                ("class", class.to_string()),
                ("query", query.to_string()),
                ("options", options.to_string()),
            ])
            .send()
            .await
            .with_context(|| format!("query huly {class}"))?;
        read_checked_response(resp, &format!("huly find-all {class}")).await
    }

    async fn fetch_status_names(&self, session: &WorkspaceSession) -> HashMap<String, String> {
        let Ok(raw) = self
            .find_all_raw(session, "tracker:class:IssueStatus", json!({}), json!({}))
            .await
        else {
            return HashMap::new();
        };
        let Ok(statuses) = parse_find_all::<HulyStatusItem>(&raw, "parse huly issue statuses")
        else {
            return HashMap::new();
        };
        statuses.into_iter().map(|s| (s.id, s.name)).collect()
    }

    async fn fetch_project_names(&self, session: &WorkspaceSession) -> HashMap<String, String> {
        let Ok(raw) = self
            .find_all_raw(
                session,
                "tracker:class:Project",
                json!({}),
                json!({ "projection": { "_id": 1, "identifier": 1, "name": 1 } }),
            )
            .await
        else {
            return HashMap::new();
        };
        let Ok(projects) = parse_find_all::<HulyProjectItem>(&raw, "parse huly projects") else {
            return HashMap::new();
        };
        projects
            .into_iter()
            .filter(|p| !p.id.is_empty())
            .map(|p| {
                let label = match (p.identifier.trim(), p.name.trim()) {
                    ("", n) => n.to_string(),
                    (id, "") => id.to_string(),
                    (id, n) if id.eq_ignore_ascii_case(n) => id.to_string(),
                    (id, n) => format!("{id} · {n}"),
                };
                (p.id, label)
            })
            .collect()
    }

    async fn fetch_person_names(&self, session: &WorkspaceSession) -> HashMap<String, String> {
        let Ok(raw) = self
            .find_all_raw(
                session,
                "contact:class:Person",
                json!({}),
                json!({ "projection": { "_id": 1, "name": 1 } }),
            )
            .await
        else {
            return HashMap::new();
        };
        let Ok(persons) = parse_find_all::<HulyPersonItem>(&raw, "parse huly persons") else {
            return HashMap::new();
        };
        persons
            .into_iter()
            .filter(|p| !p.id.is_empty())
            .map(|p| (p.id, format_person_name(&p.name)))
            .filter(|(_, n)| !n.is_empty())
            .collect()
    }

    async fn fetch_issue_labels(
        &self,
        session: &WorkspaceSession,
    ) -> HashMap<String, Vec<String>> {
        let Ok(raw) = self
            .find_all_raw(
                session,
                "tags:class:TagReference",
                json!({ "attachedToClass": "tracker:class:Issue" }),
                json!({ "projection": { "attachedTo": 1, "title": 1 } }),
            )
            .await
        else {
            return HashMap::new();
        };
        let Ok(tags) = parse_find_all::<HulyTagItem>(&raw, "parse huly tags") else {
            return HashMap::new();
        };
        let mut by_issue: HashMap<String, Vec<String>> = HashMap::new();
        for tag in tags {
            let title = tag.title.trim();
            if tag.attached_to.is_empty() || title.is_empty() {
                continue;
            }
            let entry = by_issue.entry(tag.attached_to).or_default();
            if !entry.iter().any(|existing| existing == title) {
                entry.push(title.to_string());
            }
        }
        by_issue
    }

    async fn fetch_description_blob(&self, session: &WorkspaceSession, blob_id: &str) -> Option<String> {
        let base = self.cfg.base_url.trim_end_matches('/');
        let url = format!("{base}/files/{}/{blob_id}", session.workspace_id);
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&session.token)
            .query(&[
                ("file", blob_id),
                ("workspace", session.workspace_id.as_str()),
            ])
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let raw = resp.text().await.ok()?;
        Some(render_prosemirror_or_plain(&raw))
    }

    pub async fn fetch_issues(&self) -> Result<Vec<Ticket>> {
        let session = self.select_workspace().await?;
        let (status_names, project_names, person_names, issue_labels) = tokio::join!(
            self.fetch_status_names(&session),
            self.fetch_project_names(&session),
            self.fetch_person_names(&session),
            self.fetch_issue_labels(&session),
        );
        let raw = self
            .find_all_raw(
                &session,
                "tracker:class:Issue",
                json!({}),
                json!({
                    "sort": { "modifiedOn": -1 },
                    "projection": {
                        "_id": 1,
                        "identifier": 1,
                        "title": 1,
                        "description": 1,
                        "status": 1,
                        "space": 1,
                        "priority": 1,
                        "assignee": 1,
                        "modifiedOn": 1
                    }
                }),
            )
            .await?;
        Self::parse_issues_with_lookups(
            &raw,
            &self.cfg.base_url,
            &session.workspace_url,
            &status_names,
            &project_names,
            &person_names,
            &issue_labels,
        )
    }

    pub async fn fetch_issue_details(&self, ticket: &Ticket) -> Result<TicketDetails> {
        let Some(issue_id) = ticket.external_id.as_deref() else {
            return Ok(TicketDetails {
                ticket_id: ticket.id.clone(),
                description: ticket.description.clone(),
                priority: None,
                assignee: None,
                labels: Vec::new(),
                due_date: None,
                comments: Vec::new(),
            });
        };

        let session = self.select_workspace().await?;
        let issue_raw = self
            .find_all_raw(
                &session,
                "tracker:class:Issue",
                json!({ "_id": issue_id }),
                json!({ "limit": 1 }),
            )
            .await?;
        let issue = parse_find_all::<HulyIssueItem>(&issue_raw, "parse huly issue detail")?
            .into_iter()
            .next();

        let (description, priority, assignee_id, due_date) = match issue {
            Some(iss) => {
                let desc = match iss.description {
                    Some(ref d) if looks_like_blob_ref(issue_id, d) => self
                        .fetch_description_blob(&session, d)
                        .await
                        .unwrap_or_default(),
                    Some(d) => render_prosemirror_or_plain(&d),
                    None => String::new(),
                };
                (
                    desc,
                    format_priority(iss.priority),
                    iss.assignee,
                    iss.due_date.map(|ms| ms / 1000).filter(|&s| s > 0),
                )
            }
            None => (ticket.description.clone(), None, None, None),
        };

        let assignee = if let Some(pid) = assignee_id {
            self.find_all_raw(
                &session,
                "contact:class:Person",
                json!({ "_id": pid }),
                json!({ "limit": 1, "projection": { "_id": 1, "name": 1 } }),
            )
            .await
            .ok()
            .and_then(|raw| parse_find_all::<HulyPersonItem>(&raw, "parse person").ok())
            .and_then(|mut v| v.pop())
            .map(|p| format_person_name(&p.name))
            .filter(|n| !n.is_empty())
        } else {
            None
        };

        let labels = self
            .find_all_raw(
                &session,
                "tags:class:TagReference",
                json!({ "attachedTo": issue_id }),
                json!({ "projection": { "title": 1 } }),
            )
            .await
            .ok()
            .and_then(|raw| parse_find_all::<HulyTagItem>(&raw, "parse tags").ok())
            .map(|items| items.into_iter().map(|t| t.title).collect())
            .unwrap_or_default();

        let comments = self
            .find_all_raw(
                &session,
                "chunter:class:ChatMessage",
                json!({ "attachedTo": issue_id }),
                json!({ "sort": { "createdOn": 1 } }),
            )
            .await
            .ok()
            .and_then(|raw| parse_find_all::<HulyChatMessage>(&raw, "parse comments").ok())
            .map(|msgs| {
                msgs.into_iter()
                    .map(|m| TicketComment {
                        author: m
                            .modified_by
                            .unwrap_or_else(|| "Comment".into()),
                        body: render_prosemirror_or_plain(&m.message),
                        created_at: m.created_on.map(|ms| ms / 1000).filter(|&s| s > 0),
                    })
                    .filter(|c| !c.body.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        Ok(TicketDetails {
            ticket_id: ticket.id.clone(),
            description,
            priority,
            assignee,
            labels,
            due_date,
            comments,
        })
    }

    pub async fn post_comment(&self, issue_id: &str, body: &str) -> Result<()> {
        let session = self.select_workspace().await?;

        // Look up the issue's project space so the comment transaction targets the right space.
        let space = self
            .find_all_raw(
                &session,
                "tracker:class:Issue",
                json!({ "_id": issue_id }),
                json!({ "limit": 1 }),
            )
            .await
            .ok()
            .and_then(|raw| parse_find_all::<HulyIssueItem>(&raw, "lookup issue space").ok())
            .and_then(|mut items| items.pop())
            .and_then(|item| item.space)
            .unwrap_or_else(|| "tracker:project:DefaultProject".into());

        let now_ms = Utc::now().timestamp_millis();
        let tx_id = Uuid::new_v4().to_string();
        let inner_tx_id = Uuid::new_v4().to_string();
        let msg_id = Uuid::new_v4().to_string();

        let tx = json!({
            "_id": tx_id,
            "_class": "core:class:TxCollectionCUD",
            "space": "core:space:Tx",
            "objectSpace": space,
            "objectId": issue_id,
            "objectClass": "tracker:class:Issue",
            "collection": "comments",
            "modifiedOn": now_ms,
            "modifiedBy": "core:account:System",
            "tx": {
                "_id": inner_tx_id,
                "_class": "core:class:TxCreateDoc",
                "space": "core:space:Tx",
                "objectSpace": space,
                "objectId": msg_id,
                "objectClass": "chunter:class:ChatMessage",
                "modifiedOn": now_ms,
                "modifiedBy": "core:account:System",
                "attributes": {
                    "message": body,
                    "attachments": 0
                }
            }
        });

        let url = format!(
            "{}/api/v1/tx/{}",
            session.http_endpoint, session.workspace_id
        );
        let resp = self
            .http
            .post(&url)
            .bearer_auth(&session.token)
            .json(&tx)
            .send()
            .await
            .context("post huly comment")?;
        read_checked_response(resp, "post huly comment").await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_self_hosted_huly_issues() {
        let raw = r#"[{
            "_id": "66a1",
            "identifier": "HULY-12",
            "title": "Integrate Rex OSC 7501",
            "status": "In Progress",
            "modifiedOn": 1797440505000
        }]"#;
        let tickets =
            HulyClient::parse_issues_json(raw, "https://huly.internal.example", "eng").unwrap();
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].external_key, "HULY-12");
        assert_eq!(tickets[0].updated_at, 1797440505);
        assert_eq!(
            tickets[0].url.as_deref(),
            Some("https://huly.internal.example/workbench/eng/tracker/HULY-12")
        );
    }

    #[test]
    fn parses_find_all_object_envelope_and_resolves_statuses() {
        let raw = r#"{
            "value": [
                {
                    "_id": "iss-1",
                    "identifier": "LOOM-7",
                    "title": "Fix Huly REST sync",
                    "description": "iss-1-description-1797440504780",
                    "status": "tracker:status:InProgress",
                    "space": "proj-1"
                },
                {
                    "_id": "iss-2",
                    "identifier": "LOOM-8",
                    "title": "Fallback status",
                    "status": "tracker:status:Todo"
                }
            ],
            "total": 2
        }"#;
        let mut statuses = HashMap::new();
        statuses.insert("tracker:status:InProgress".into(), "In Progress".into());

        let tickets = HulyClient::parse_issues_with_lookups(
            raw,
            "https://huly.internal.example/",
            "eng",
            &statuses,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(tickets.len(), 2);
        assert_eq!(tickets[0].status, "In Progress");
        assert_eq!(tickets[0].description, "");
        assert_eq!(tickets[1].status, "Todo");
        assert_eq!(
            tickets[0].url.as_deref(),
            Some("https://huly.internal.example/workbench/eng/tracker/LOOM-7")
        );
    }

    #[test]
    fn renders_prosemirror_doc_to_readable_text() {
        let pm = r#"{
            "type": "doc",
            "content": [
                {"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Summary"}]},
                {"type": "paragraph", "content": [
                    {"type": "text", "text": "See "},
                    {"type": "text", "text": "the doc", "marks": [{"type": "link", "attrs": {"href": "https://example.com"}}]}
                ]},
                {"type": "bulletList", "content": [
                    {"type": "listItem", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Item one"}]}]},
                    {"type": "listItem", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Item two"}]}]}
                ]}
            ]
        }"#;
        let rendered = render_prosemirror_or_plain(pm);
        assert!(rendered.contains("## Summary"));
        assert!(rendered.contains("See the doc (https://example.com)"));
        assert!(rendered.contains("• Item one"));
        assert!(rendered.contains("• Item two"));
    }

    #[test]
    fn formats_person_names() {
        assert_eq!(format_person_name("Jones,Tim"), "Tim Jones");
        assert_eq!(format_person_name("Jane Doe"), "Jane Doe");
    }

    #[test]
    fn resolves_ws_and_relative_endpoints() {
        assert_eq!(
            resolve_http_url("https://huly.example.com/", "wss://huly.example.com/_transactor/"),
            "https://huly.example.com/_transactor"
        );
        assert_eq!(
            resolve_http_url("http://localhost:8087", "ws://localhost:3333"),
            "http://localhost:3333"
        );
        assert_eq!(
            resolve_http_url("https://huly.example.com", "/_accounts"),
            "https://huly.example.com/_accounts"
        );
    }

    #[test]
    fn parses_select_workspace_rpc_response() {
        let raw = r#"{
            "result": {
                "endpoint": "wss://huly.example.com/_transactor",
                "token": "ws-jwt-token",
                "workspace": "ws-uuid-123",
                "workspaceUrl": "ksm"
            }
        }"#;
        let session = parse_account_rpc(raw, "https://huly.example.com", "KSM").unwrap();
        assert_eq!(session.http_endpoint, "https://huly.example.com/_transactor");
        assert_eq!(session.workspace_id, "ws-uuid-123");
        assert_eq!(session.workspace_url, "ksm");
        assert_eq!(session.token, "ws-jwt-token");
    }

    #[test]
    fn parses_detail_doc_when_id_is_omitted() {
        let raw = r#"{
            "dataType": "TotalArray",
            "total": -1,
            "value": [{
                "identifier": "PTOPS-382",
                "title": "Test issue without _id",
                "description": "6b22-description-1797435395980",
                "status": "tracker:status:Backlog",
                "priority": 2,
                "assignee": null,
                "dueDate": null
            }]
        }"#;
        let items: Vec<HulyIssueItem> = parse_find_all(raw, "parse huly issue detail").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, "PTOPS-382");
        assert_eq!(format_priority(items[0].priority), Some("High".into()));
    }

    #[test]
    fn html_response_reports_body_snippet() {
        let err = HulyClient::parse_issues_json(
            "<!doctype html><html><body>Not JSON</body></html>",
            "https://huly.example.com",
            "eng",
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("<!doctype html>"), "unexpected error: {msg}");
    }
}
