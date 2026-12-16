use anyhow::{Context, Result};
use chrono::Utc;
use loom_core::models::{Ticket, TicketProvider};
use serde::Deserialize;
use serde_json::json;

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
    url: Option<String>,
}

impl HulyClient {
    pub fn new(cfg: HulyConfig) -> Self {
        Self {
            http: reqwest::Client::new(),
            cfg,
        }
    }

    pub fn parse_issues_json(raw: &str, base_url: &str, workspace: &str) -> Result<Vec<Ticket>> {
        let items: Vec<HulyIssueItem> =
            serde_json::from_str(raw).context("parse self-hosted huly issues")?;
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
                    status: item.status.unwrap_or_else(|| "Backlog".into()),
                    url: Some(url),
                    default_host_id: None,
                    workspace_path: None,
                    updated_at: now,
                }
            })
            .collect())
    }

    pub async fn fetch_issues(&self) -> Result<Vec<Ticket>> {
        let base = self.cfg.base_url.trim_end_matches('/');
        let url = format!(
            "{base}/api/v1/workspaces/{}/tracker/issues",
            self.cfg.workspace
        );
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&self.cfg.token)
            .send()
            .await
            .context("fetch self-hosted huly issues")?;
        let text = resp.text().await?;
        Self::parse_issues_json(&text, &self.cfg.base_url, &self.cfg.workspace)
    }

    pub async fn post_comment(&self, issue_id: &str, body: &str) -> Result<()> {
        let base = self.cfg.base_url.trim_end_matches('/');
        let url = format!(
            "{base}/api/v1/workspaces/{}/tracker/issues/{issue_id}/comments",
            self.cfg.workspace
        );
        self.http
            .post(&url)
            .bearer_auth(&self.cfg.token)
            .json(&json!({ "message": body }))
            .send()
            .await
            .context("post huly comment")?;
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
}
