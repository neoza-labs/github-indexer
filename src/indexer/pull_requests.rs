use crate::config::PullRequestsConfig;
use crate::github::GitHubClient;
use crate::models::{Document, DocumentMetadata, PullRequest};
use anyhow::Result;
use chrono::{Duration, Utc};
use tracing::info;

pub struct PullRequestsIndexer {
    client: GitHubClient,
    config: PullRequestsConfig,
}

impl PullRequestsIndexer {
    pub fn new(client: GitHubClient, config: PullRequestsConfig) -> Self {
        Self { client, config }
    }

    pub async fn index_pull_requests(&self, owner: &str, repo: &str) -> Result<Vec<Document>> {
        info!("Indexing pull requests for {}/{}", owner, repo);

        let mut documents = Vec::new();
        let cutoff_date = Utc::now() - Duration::days(self.config.merged_since_days as i64);

        for state in &self.config.include_states {
            let prs = self.client.list_pull_requests(owner, repo, state).await?;

            for pr in prs {
                // Filter merged PRs by date
                if state == "merged" || state == "closed" {
                    if let Some(merged_at) = pr.merged_at {
                        if merged_at < cutoff_date {
                            continue;
                        }
                    } else if state == "merged" {
                        // Skip closed but not merged PRs when looking for merged
                        continue;
                    }
                }

                let doc = self.pr_to_document(&pr, owner, repo);
                documents.push(doc);
            }
        }

        info!(
            "Indexed {} pull requests from {}/{}",
            documents.len(),
            owner,
            repo
        );
        Ok(documents)
    }

    fn pr_to_document(&self, pr: &PullRequest, owner: &str, repo: &str) -> Document {
        let mut text = format!("# Pull Request #{}: {}\n\n", pr.number, pr.title);

        if let Some(body) = &pr.body {
            text.push_str(&format!("{}\n\n", body));
        }

        text.push_str(&format!("State: {}\n", pr.state));

        if let Some(merged_at) = pr.merged_at {
            text.push_str(&format!("Merged at: {}\n", merged_at));
        }

        let metadata = DocumentMetadata {
            source_type: "pull_request".to_string(),
            source_id: pr.id.to_string(),
            repository: format!("{}/{}", owner, repo),
            title: format!("PR #{}: {}", pr.number, pr.title),
            url: pr.html_url.clone(),
            path: None,
            labels: None,
            created_at: pr.created_at,
            updated_at: pr.updated_at,
        };

        Document { text, metadata }
    }
}
