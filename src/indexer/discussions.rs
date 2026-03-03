use crate::github::GitHubClient;
use crate::models::{Discussion, Document, DocumentMetadata};
use anyhow::Result;
use tracing::info;

pub struct DiscussionsIndexer {
    client: GitHubClient,
}

impl DiscussionsIndexer {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    pub async fn index_discussions(&self, owner: &str, repo: &str) -> Result<Vec<Document>> {
        info!("Indexing discussions for {}/{}", owner, repo);

        let discussions = self.client.get_discussions(owner, repo).await?;
        let documents: Vec<Document> = discussions
            .iter()
            .map(|d| self.discussion_to_document(d, owner, repo))
            .collect();

        info!(
            "Indexed {} discussions from {}/{}",
            documents.len(),
            owner,
            repo
        );
        Ok(documents)
    }

    fn discussion_to_document(&self, discussion: &Discussion, owner: &str, repo: &str) -> Document {
        let text = format!(
            "# Discussion #{}: {}\n\nCategory: {}\n\n{}",
            discussion.number, discussion.title, discussion.category, discussion.body
        );

        let metadata = DocumentMetadata {
            source_type: "discussion".to_string(),
            source_id: discussion.id.clone(),
            repository: format!("{}/{}", owner, repo),
            title: format!("Discussion #{}: {}", discussion.number, discussion.title),
            url: discussion.url.clone(),
            path: None,
            labels: Some(vec![discussion.category.clone()]),
            created_at: discussion.created_at,
            updated_at: discussion.updated_at,
        };

        Document { text, metadata }
    }
}
