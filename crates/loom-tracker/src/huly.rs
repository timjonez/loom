use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use loom_core::models::{Ticket, TicketProvider};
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
    #[serde(alias = "_id")]
    id: String,
    #[serde(alias = "identifier", default)]
    key: String,
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    space: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HulyStatusItem {
    #[serde(alias = "_id")]
    id: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FindAllEnvelope<T> {
    Array(Vec<T>),
    Object { value: Vec<T> },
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

fn parse_find_all<T: for<'de> Deserialize<'de>>(raw: &str, context: &str) -> Result<Vec<T>> {
    let env: FindAllEnvelope<T> = serde_json::from_str(raw)
        .map_err(|e| anyhow!("{context}: {e} (body: {})", body_snippet(raw)))?;
    Ok(match env {
        FindAllEnvelope::Array(v) | FindAllEnvelope::Object { value: v } => v,
    })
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
        Self::parse_issues_with_statuses(raw, base_url, workspace, &HashMap::new())
    }

    fn parse_issues_with_statuses(
        raw: &str,
        base_url: &str,
        workspace: &str,
        status_names: &HashMap<String, String>,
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
                Ticket {
                    id: format!("huly:{}", item.id),
                    provider: TicketProvider::Huly,
                    external_id: Some(item.id),
                    external_key: key,
                    title: item.title,
                    description: item.description.unwrap_or_default(),
                    status: format_status(item.status.as_deref(), status_names),
                    url: Some(url),
                    updated_at: now,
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

    pub async fn fetch_issues(&self) -> Result<Vec<Ticket>> {
        let session = self.select_workspace().await?;
        let status_names = self.fetch_status_names(&session).await;
        let raw = self
            .find_all_raw(
                &session,
                "tracker:class:Issue",
                json!({}),
                json!({ "limit": 200, "sort": { "modifiedOn": -1 } }),
            )
            .await?;
        Self::parse_issues_with_statuses(
            &raw,
            &self.cfg.base_url,
            &session.workspace_url,
            &status_names,
        )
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
            "status": "In Progress"
        }]"#;
        let tickets =
            HulyClient::parse_issues_json(raw, "https://huly.internal.example", "eng").unwrap();
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].external_key, "HULY-12");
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

        let tickets = HulyClient::parse_issues_with_statuses(
            raw,
            "https://huly.internal.example/",
            "eng",
            &statuses,
        )
        .unwrap();
        assert_eq!(tickets.len(), 2);
        assert_eq!(tickets[0].status, "In Progress");
        assert_eq!(tickets[1].status, "Todo");
        assert_eq!(
            tickets[0].url.as_deref(),
            Some("https://huly.internal.example/workbench/eng/tracker/LOOM-7")
        );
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
                "workspace": "ws-uuid-123"
            }
        }"#;
        let session = parse_account_rpc(raw, "https://huly.example.com", "eng").unwrap();
        assert_eq!(session.http_endpoint, "https://huly.example.com/_transactor");
        assert_eq!(session.workspace_id, "ws-uuid-123");
        assert_eq!(session.token, "ws-jwt-token");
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
