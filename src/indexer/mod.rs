pub mod issues;
pub mod pull_requests;
pub mod repository;

pub use issues::IssuesIndexer;
pub use pull_requests::PullRequestsIndexer;
pub use repository::RepositoryIndexer;

use crate::github::GitHubClient;
use crate::models::{Discussion, Document, DocumentMetadata, WikiPage};
use anyhow::Result;
use tracing::info;

pub async fn index_discussions(client: &GitHubClient, owner: &str, repo: &str) -> Result<Vec<Document>> {
    info!("Indexing discussions for {}/{}", owner, repo);

    let discussions = client.get_discussions(owner, repo).await?;
    let documents: Vec<Document> = discussions
        .iter()
        .map(|d| discussion_to_document(d, owner, repo))
        .collect();

    info!(
        "Indexed {} discussions from {}/{}",
        documents.len(),
        owner,
        repo
    );
    Ok(documents)
}

fn discussion_to_document(discussion: &Discussion, owner: &str, repo: &str) -> Document {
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

pub async fn index_wiki(client: &GitHubClient, owner: &str, repo: &str) -> Result<Vec<Document>> {
    info!("Indexing wiki for {}/{}", owner, repo);

    let wiki_pages = client.get_wiki_pages(owner, repo).await?;
    let documents: Vec<Document> = wiki_pages
        .iter()
        .map(|page| wiki_page_to_document(page, owner, repo))
        .collect();

    info!(
        "Indexed {} wiki pages from {}/{}",
        documents.len(),
        owner,
        repo
    );
    Ok(documents)
}

fn wiki_page_to_document(page: &WikiPage, owner: &str, repo: &str) -> Document {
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
