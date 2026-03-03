use crate::config::Config;
use crate::embedding::EmbeddingClient;
use crate::github::GitHubClient;
use crate::indexer::{DiscussionsIndexer, IssuesIndexer, PullRequestsIndexer, RepositoryIndexer, WikiIndexer};
use crate::sync::SyncTracker;
use anyhow::{Context, Result};
use chrono::Utc;
use sqlx::PgPool;
use std::sync::Arc;
use tracing::{error, info, warn};

pub struct IndexingScheduler {
    config: Arc<Config>,
    github_client: Arc<GitHubClient>,
    embedding_client: Arc<EmbeddingClient>,
    sync_tracker: Arc<SyncTracker>,
}

impl IndexingScheduler {
    pub fn new(
        config: Config,
        github_client: GitHubClient,
        embedding_client: EmbeddingClient,
        pool: PgPool,
    ) -> Self {
        Self {
            config: Arc::new(config),
            github_client: Arc::new(github_client),
            embedding_client: Arc::new(embedding_client),
            sync_tracker: Arc::new(SyncTracker::new(pool)),
        }
    }

    pub async fn run_full_sync(&self) -> Result<()> {
        info!("Starting full synchronization");

        for org in &self.config.github.organizations {
            if let Err(e) = self.sync_organization(org, false).await {
                error!("Failed to sync organization {}: {}", org, e);
            }
        }

        info!("Full synchronization completed");
        Ok(())
    }

    pub async fn run_incremental_sync(&self) -> Result<()> {
        info!("Starting incremental synchronization");

        for org in &self.config.github.organizations {
            if let Err(e) = self.sync_organization(org, true).await {
                error!("Failed to incrementally sync organization {}: {}", org, e);
            }
        }

        info!("Incremental synchronization completed");
        Ok(())
    }

    pub async fn sync_repository(&self, owner: &str, repo: &str) -> Result<()> {
        info!("Syncing repository {}/{}", owner, repo);

        let full_name = format!("{}/{}", owner, repo);
        let mut all_documents = Vec::new();

        // Index repository files
        if self.is_source_enabled("repositories") {
            let repo_indexer = RepositoryIndexer::new(
                (*self.github_client).clone(),
                self.config.indexing.repositories.clone(),
            );

            // Create a minimal Repository struct for indexing
            let repo_obj = crate::models::Repository {
                id: 0,
                name: repo.to_string(),
                full_name: full_name.clone(),
                description: None,
                default_branch: "main".to_string(),
                html_url: format!("https://github.com/{}/{}", owner, repo),
                updated_at: Utc::now(),
            };

            match repo_indexer.index_repository(&repo_obj).await {
                Ok(docs) => {
                    info!("Indexed {} documents from repository files", docs.len());
                    all_documents.extend(docs);
                }
                Err(e) => {
                    warn!("Failed to index repository files: {}", e);
                }
            }
        }

        // Index issues
        if self.is_source_enabled("issues") {
            let issues_indexer = IssuesIndexer::new(
                (*self.github_client).clone(),
                self.config.indexing.issues.clone(),
            );

            match issues_indexer.index_issues(owner, repo).await {
                Ok(docs) => {
                    info!("Indexed {} issues", docs.len());
                    all_documents.extend(docs);
                }
                Err(e) => {
                    warn!("Failed to index issues: {}", e);
                }
            }
        }

        // Index pull requests
        if self.is_source_enabled("pull_requests") {
            let pr_indexer = PullRequestsIndexer::new(
                (*self.github_client).clone(),
                self.config.indexing.pull_requests.clone(),
            );

            match pr_indexer.index_pull_requests(owner, repo).await {
                Ok(docs) => {
                    info!("Indexed {} pull requests", docs.len());
                    all_documents.extend(docs);
                }
                Err(e) => {
                    warn!("Failed to index pull requests: {}", e);
                }
            }
        }

        // Index discussions
        if self.is_source_enabled("discussions") {
            let discussions_indexer = DiscussionsIndexer::new((*self.github_client).clone());

            match discussions_indexer.index_discussions(owner, repo).await {
                Ok(docs) => {
                    info!("Indexed {} discussions", docs.len());
                    all_documents.extend(docs);
                }
                Err(e) => {
                    warn!("Failed to index discussions: {}", e);
                }
            }
        }

        // Index wiki
        if self.is_source_enabled("wikis") {
            let wiki_indexer = WikiIndexer::new((*self.github_client).clone());

            match wiki_indexer.index_wiki(owner, repo).await {
                Ok(docs) => {
                    info!("Indexed {} wiki pages", docs.len());
                    all_documents.extend(docs);
                }
                Err(e) => {
                    warn!("Failed to index wiki: {}", e);
                }
            }
        }

        // Filter documents that have changed
        let mut changed_documents = Vec::new();
        for doc in all_documents {
            let source_id = &doc.metadata.source_id;
            let item_type = &doc.metadata.source_type;

            match self.sync_tracker.has_changed(item_type, source_id, &doc.text).await {
                Ok(true) => {
                    changed_documents.push(doc);
                }
                Ok(false) => {
                    // Document unchanged, skip
                }
                Err(e) => {
                    warn!("Failed to check if document changed: {}", e);
                    // Include on error to be safe
                    changed_documents.push(doc);
                }
            }
        }

        info!(
            "Found {} changed documents for {}/{}",
            changed_documents.len(),
            owner,
            repo
        );

        // Embed changed documents
        if !changed_documents.is_empty() {
            self.embedding_client
                .batch_embed(changed_documents.clone(), &self.config.embedding.collection)
                .await
                .context("Failed to embed documents")?;

            // Record indexed items
            for doc in changed_documents {
                let metadata = serde_json::to_value(&doc.metadata)?;
                self.sync_tracker
                    .record_indexed(
                        doc.metadata.source_type.clone(),
                        doc.metadata.source_id.clone(),
                        doc.metadata.repository.clone(),
                        doc.metadata.path.clone(),
                        &doc.text,
                        metadata,
                    )
                    .await?;
            }
        }

        info!("Successfully synced repository {}/{}", owner, repo);
        Ok(())
    }

    async fn sync_organization(&self, org: &str, incremental: bool) -> Result<()> {
        info!("Syncing organization: {} (incremental: {})", org, incremental);

        let repositories = self.github_client.list_repositories(org).await?;

        let repo_indexer = RepositoryIndexer::new(
            (*self.github_client).clone(),
            self.config.indexing.repositories.clone(),
        );

        for repo in repositories {
            // Check if repository matches patterns
            if !repo_indexer.matches_patterns(&repo.name) {
                info!("Skipping repository {} (pattern mismatch)", repo.full_name);
                continue;
            }

            let parts: Vec<&str> = repo.full_name.split('/').collect();
            if parts.len() != 2 {
                warn!("Invalid repository name: {}", repo.full_name);
                continue;
            }

            if let Err(e) = self.sync_repository(parts[0], parts[1]).await {
                error!("Failed to sync repository {}: {}", repo.full_name, e);
            }
        }

        Ok(())
    }

    fn is_source_enabled(&self, source: &str) -> bool {
        self.config.indexing.enabled_sources.contains(&source.to_string())
    }
}
