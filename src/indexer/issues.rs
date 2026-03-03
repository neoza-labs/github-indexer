use crate::config::IssuesConfig;
use crate::github::GitHubClient;
use crate::models::{Document, DocumentMetadata, Issue};
use anyhow::Result;
use chrono::{Duration, Utc};
use tracing::info;

pub struct IssuesIndexer {
    client: GitHubClient,
    config: IssuesConfig,
}

impl IssuesIndexer {
    pub fn new(client: GitHubClient, config: IssuesConfig) -> Self {
        Self { client, config }
    }

    pub async fn index_issues(&self, owner: &str, repo: &str) -> Result<Vec<Document>> {
        info!("Indexing issues for {}/{}", owner, repo);

        let mut documents = Vec::new();
        let cutoff_date = Utc::now() - Duration::days(self.config.closed_since_days as i64);

        for state in &self.config.include_states {
            let issues = self.client.list_issues(owner, repo, state).await?;

            for issue in issues {
                // Filter closed issues by date
                if state == "closed" {
                    if let Some(closed_at) = issue.closed_at {
                        if closed_at < cutoff_date {
                            continue;
                        }
                    }
                }

                let doc = self.issue_to_document(&issue, owner, repo);
                documents.push(doc);
            }
        }

        info!(
            "Indexed {} issues from {}/{}",
            documents.len(),
            owner,
            repo
        );
        Ok(documents)
    }

    fn issue_to_document(&self, issue: &Issue, owner: &str, repo: &str) -> Document {
        let mut text = format!("# Issue #{}: {}\n\n", issue.number, issue.title);

        if let Some(body) = &issue.body {
            text.push_str(&format!("{}\n\n", body));
        }

        // Add labels
        if !issue.labels.is_empty() {
            text.push_str(&format!("Labels: {}\n", issue.labels.join(", ")));
        }

        // Add assignees
        if !issue.assignees.is_empty() {
            text.push_str(&format!("Assignees: {}\n", issue.assignees.join(", ")));
        }

        let metadata = DocumentMetadata {
            source_type: "issue".to_string(),
            source_id: issue.id.to_string(),
            repository: format!("{}/{}", owner, repo),
            title: format!("Issue #{}: {}", issue.number, issue.title),
            url: issue.html_url.clone(),
            path: None,
            labels: Some(issue.labels.clone()),
            created_at: issue.created_at,
            updated_at: issue.updated_at,
        };

        Document { text, metadata }
    }
}
