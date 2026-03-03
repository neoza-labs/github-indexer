use crate::github::GitHubClient;
use crate::models::{Document, DocumentMetadata, WikiPage};
use anyhow::Result;
use tracing::info;

pub struct WikiIndexer {
    client: GitHubClient,
}

impl WikiIndexer {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    pub async fn index_wiki(&self, owner: &str, repo: &str) -> Result<Vec<Document>> {
        info!("Indexing wiki for {}/{}", owner, repo);

        let wiki_pages = self.client.get_wiki_pages(owner, repo).await?;
        let documents: Vec<Document> = wiki_pages
            .iter()
            .map(|page| self.wiki_page_to_document(page, owner, repo))
            .collect();

        info!(
            "Indexed {} wiki pages from {}/{}",
            documents.len(),
            owner,
            repo
        );
        Ok(documents)
    }

    fn wiki_page_to_document(&self, page: &WikiPage, owner: &str, repo: &str) -> Document {
        let text = format!("# {}\n\n{}", page.title, page.content);

        let metadata = DocumentMetadata {
            source_type: "wiki".to_string(),
            source_id: page.title.clone(),
            repository: format!("{}/{}", owner, repo),
            title: format!("Wiki: {}", page.title),
            url: page.html_url.clone(),
            path: Some(page.title.clone()),
            labels: None,
            created_at: page.updated_at,
            updated_at: page.updated_at,
        };

        Document { text, metadata }
    }
}
