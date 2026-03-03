use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    pub github: GitHubConfig,
    pub indexing: IndexingConfig,
    pub embedding: EmbeddingConfig,
    pub database: DatabaseConfig,
    pub scheduler: SchedulerConfig,
    pub webhooks: WebhookConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GitHubConfig {
    pub token: String,
    pub organizations: Vec<String>,
    pub rate_limit: RateLimitConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RateLimitConfig {
    pub requests_per_hour: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct IndexingConfig {
    pub enabled_sources: Vec<String>,
    pub repositories: RepositoryConfig,
    pub issues: IssuesConfig,
    pub pull_requests: PullRequestsConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RepositoryConfig {
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub file_patterns: Vec<String>,
    pub max_file_size_kb: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct IssuesConfig {
    pub include_states: Vec<String>,
    pub closed_since_days: u32,
    pub min_comments: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PullRequestsConfig {
    pub include_states: Vec<String>,
    pub merged_since_days: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EmbeddingConfig {
    pub service_url: String,
    pub collection: String,
    pub batch_size: usize,
    pub retry_attempts: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DatabaseConfig {
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SchedulerConfig {
    pub full_sync_cron: String,
    pub incremental_sync_cron: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WebhookConfig {
    pub enabled: bool,
    pub port: u16,
    pub secret: String,
}

impl Config {
    pub fn from_file<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let config = config::Config::builder()
            .add_source(config::File::from(path.as_ref()))
            .add_source(config::Environment::with_prefix("GITHUB_INDEXER").separator("__"))
            .build()?;

        Ok(config.try_deserialize()?)
    }
}
