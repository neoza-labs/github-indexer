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

        // Materialize the merged config (YAML + GITHUB_INDEXER__ overrides) as JSON so we
        // can run a `${VAR}` expansion pass. config-rs does not expand env references in
        // literal values, so YAML like `token: ${GITHUB_TOKEN}` would otherwise be passed
        // through verbatim. This lets the standard env vars (GITHUB_TOKEN, DATABASE_URL,
        // GITHUB_WEBHOOK_SECRET, ...) that the README/.env.example document actually work.
        let mut value: serde_json::Value = config.try_deserialize()?;
        expand_env_vars(&mut value);

        Ok(serde_json::from_value(value)?)
    }
}

/// Recursively expand `${VAR}` references inside every string in the config tree using
/// the process environment. Unset variables are left as-is so the failure is visible.
fn expand_env_vars(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => {
            if s.contains("${") {
                *s = expand_str(s);
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(expand_env_vars),
        serde_json::Value::Object(map) => map.values_mut().for_each(expand_env_vars),
        _ => {}
    }
}

/// Replace every `${VAR}` occurrence in `input` with `std::env::var("VAR")`.
/// A reference to an unset variable is left untouched.
fn expand_str(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match std::env::var(name) {
                    Ok(val) => out.push_str(&val),
                    Err(_) => {
                        // Keep the literal reference so misconfiguration is obvious.
                        out.push_str("${");
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                // No closing brace; emit the remainder verbatim.
                out.push_str("${");
                rest = after;
            }
        }
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn expands_env_references_in_yaml() {
        // Use unique var names to avoid clashing with other tests / the real env.
        std::env::set_var("TEST_DATABASE_URL_EXPAND", "postgres://u:p@db:5432/idx");
        std::env::set_var("TEST_GITHUB_TOKEN_EXPAND", "ghp_secrettoken");

        let yaml = r#"
github:
  token: ${TEST_GITHUB_TOKEN_EXPAND}
  organizations:
    - neoza-labs
  rate_limit:
    requests_per_hour: 4000
indexing:
  enabled_sources: [repositories]
  repositories:
    include_patterns: []
    exclude_patterns: []
    file_patterns: ["**/*.md"]
    max_file_size_kb: 500
  issues:
    include_states: [open]
    closed_since_days: 90
    min_comments: 0
  pull_requests:
    include_states: [open]
    merged_since_days: 180
embedding:
  service_url: "http://embedding-service:8084"
  collection: github
  batch_size: 50
  retry_attempts: 3
database:
  url: ${TEST_DATABASE_URL_EXPAND}
scheduler:
  full_sync_cron: "0 2 * * *"
  incremental_sync_cron: "0 */2 * * *"
webhooks:
  enabled: true
  port: 8085
  secret: ${GITHUB_WEBHOOK_SECRET}
"#;

        let mut file = tempfile::Builder::new().suffix(".yaml").tempfile().unwrap();
        file.write_all(yaml.as_bytes()).unwrap();

        // Ensure this one is unset so the unresolved reference is preserved verbatim.
        std::env::remove_var("GITHUB_WEBHOOK_SECRET");

        let cfg = Config::from_file(file.path()).unwrap();

        assert_eq!(cfg.database.url, "postgres://u:p@db:5432/idx");
        assert_eq!(cfg.github.token, "ghp_secrettoken");
        // Unset variable is left as the literal reference.
        assert_eq!(cfg.webhooks.secret, "${GITHUB_WEBHOOK_SECRET}");
    }

    #[test]
    fn github_indexer_env_override_still_works() {
        std::env::set_var("GITHUB_INDEXER__EMBEDDING__COLLECTION", "overridden");

        let yaml = r#"
github:
  token: t
  organizations: [neoza-labs]
  rate_limit:
    requests_per_hour: 4000
indexing:
  enabled_sources: [repositories]
  repositories:
    include_patterns: []
    exclude_patterns: []
    file_patterns: []
    max_file_size_kb: 500
  issues:
    include_states: [open]
    closed_since_days: 90
    min_comments: 0
  pull_requests:
    include_states: [open]
    merged_since_days: 180
embedding:
  service_url: "http://embedding-service:8084"
  collection: github
  batch_size: 50
  retry_attempts: 3
database:
  url: postgres://localhost/db
scheduler:
  full_sync_cron: "0 2 * * *"
  incremental_sync_cron: "0 */2 * * *"
webhooks:
  enabled: false
  port: 8085
  secret: s
"#;

        let mut file = tempfile::Builder::new().suffix(".yaml").tempfile().unwrap();
        file.write_all(yaml.as_bytes()).unwrap();

        let cfg = Config::from_file(file.path()).unwrap();
        std::env::remove_var("GITHUB_INDEXER__EMBEDDING__COLLECTION");

        assert_eq!(cfg.embedding.collection, "overridden");
    }
}
