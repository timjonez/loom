use anyhow::{Context, Result};
use chrono::Utc;
use loom_core::models::Ticket;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub struct LinearClient {
    http: reqwest::Client,
    api_key: String,
    endpoint: String,
}

#[derive(Debug, Deserialize)]
struct LinearGraphQlResp {
    data: Option<LinearData>,
    errors: Option<Vec<Value>>,
}

#[derive(Debug, Deserialize)]
struct LinearData {
    issues: Option<LinearIssueConn>,
}

#[derive(Debug, Deserialize)]
struct LinearIssueConn {
    nodes: Vec<LinearIssueNode>,
}

#[derive(Debug, Deserialize)]
struct LinearIssueNode {
    id: String,
    identifier: String,
    title: String,
    description: Option<String>,
    url: Option<String>,
    state: Option<LinearState>,
}

#[derive(Debug, Deserialize)]
struct LinearState {
    name: String,
}

impl LinearClient {
    pub fn new(api_key: String) -> Self {
        Self {
            http: reqwest::Client::new(),
            api_key,
            endpoint: "https://api.linear.app/graphql".into(),
        }
    }

    pub fn parse_issues_json(raw: &str) -> Result<Vec<Ticket>> {
        let resp: LinearGraphQlResp =
            serde_json::from_str(raw).context("parse linear graphql response")?;
        if let Some(errs) = resp.errors {
            if !errs.is_empty() {
                anyhow::bail!("linear graphql errors: {:?}", errs);
            }
        }
        let now = Utc::now().timestamp();
        let nodes = resp
            .data
            .and_then(|d| d.issues)
            .map(|c| c.nodes)
            .unwrap_or_default();

        Ok(nodes
            .into_iter()
            .map(|n| {
                let project = n
                    .identifier
                    .split_once('-')
                    .map(|(prefix, _)| prefix.to_string());
                Ticket {
                    id: format!("linear:{}", n.id),
                    provider: crate::LinearPlugin::ID.into(),
                    external_id: Some(n.id),
                    external_key: n.identifier,
                    title: n.title,
                    description: n.description.unwrap_or_default(),
                    status: n.state.map(|s| s.name).unwrap_or_else(|| "Todo".into()),
                    project,
                    priority: None,
                    assignee: None,
                    labels: Vec::new(),
                    url: n.url,
                    updated_at: now,
                    profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
                }
            })
            .collect())
    }

    pub async fn fetch_active_issues(&self) -> Result<Vec<Ticket>> {
        let query = r#"
            query LoomActiveIssues {
                issues(first: 50, orderBy: updatedAt) {
                    nodes {
                        id
                        identifier
                        title
                        description
                        url
                        state { name }
                    }
                }
            }
        "#;
        let resp = self
            .http
            .post(&self.endpoint)
            .header("Authorization", &self.api_key)
            .json(&json!({ "query": query }))
            .send()
            .await
            .context("linear graphql request")?;
        let text = resp.text().await?;
        Self::parse_issues_json(&text)
    }

    pub async fn post_comment(&self, issue_id: &str, body: &str) -> Result<()> {
        let mutation = r#"
            mutation LoomComment($issueId: String!, $body: String!) {
                commentCreate(input: { issueId: $issueId, body: $body }) {
                    success
                }
            }
        "#;
        self.http
            .post(&self.endpoint)
            .header("Authorization", &self.api_key)
            .json(&json!({
                "query": mutation,
                "variables": { "issueId": issue_id, "body": body }
            }))
            .send()
            .await
            .context("linear commentCreate")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linear_issues_payload() {
        let raw = r#"{
            "data": {
                "issues": {
                    "nodes": [{
                        "id": "uuid-1",
                        "identifier": "ENG-101",
                        "title": "Add SSH multiplexing",
                        "description": "ControlMaster",
                        "url": "https://linear.app/team/issue/ENG-101",
                        "state": { "name": "In Progress" }
                    }]
                }
            }
        }"#;
        let tickets = LinearClient::parse_issues_json(raw).unwrap();
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].external_key, "ENG-101");
        assert_eq!(tickets[0].status, "In Progress");
    }
}
