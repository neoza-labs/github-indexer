use crate::config::RepositoryConfig;
use crate::github::GitHubClient;
use crate::models::{Document, DocumentMetadata, Repository};
use anyhow::Result;
use chrono::Utc;
use std::collections::HashSet;
use tracing::{debug, info, warn};

const MAX_CHUNK_SIZE: usize = 1000; // tokens approximation
const CHARS_PER_TOKEN: usize = 4; // rough estimate

/// Upper bound on the number of files fetched per repository, to keep a single
/// repo's tree walk from exhausting the GitHub rate limit on very large repos.
const MAX_FILES_PER_REPO: usize = 2000;

pub struct RepositoryIndexer {
    client: GitHubClient,
    config: RepositoryConfig,
}

impl RepositoryIndexer {
    pub fn new(client: GitHubClient, config: RepositoryConfig) -> Self {
        Self { client, config }
    }

    pub async fn index_repository(&self, repo: &Repository) -> Result<Vec<Document>> {
        info!("Indexing repository: {}", repo.full_name);

        let mut documents = Vec::new();
        let parts: Vec<&str> = repo.full_name.split('/').collect();
        if parts.len() != 2 {
            warn!("Invalid repository name: {}", repo.full_name);
            return Ok(documents);
        }

        let owner = parts[0];
        let repo_name = parts[1];

        // Tracks paths already indexed so the tree walk doesn't re-fetch the README.
        let mut seen: HashSet<String> = HashSet::new();

        // Index README with a friendly explicit title.
        if let Some(readme) = self.get_readme(owner, repo_name).await? {
            if let Some(path) = &readme.metadata.path {
                seen.insert(path.clone());
            }
            documents.push(readme);
        }

        // Walk the default branch tree and index every file matching the configured
        // `file_patterns` (honoring size limits and exclusions).
        let tree_docs = self.index_tree_files(owner, repo_name, repo, &mut seen).await?;
        documents.extend(tree_docs);

        info!(
            "Indexed {} documents from repository {}",
            documents.len(),
            repo.full_name
        );
        Ok(documents)
    }

    /// Recursively walk the default branch tree and index files whose path matches one
    /// of the configured `file_patterns`. Replaces the previous hardcoded path list so
    /// the actual globbed files (READMEs, code, docs, Dockerfiles, ...) get indexed.
    async fn index_tree_files(
        &self,
        owner: &str,
        repo_name: &str,
        repo: &Repository,
        seen: &mut HashSet<String>,
    ) -> Result<Vec<Document>> {
        let mut documents = Vec::new();

        let files = match self
            .client
            .list_tree_files(owner, repo_name, &repo.default_branch)
            .await
        {
            Ok(f) => f,
            Err(e) => {
                warn!("Could not list tree for {}/{}: {}", owner, repo_name, e);
                return Ok(documents);
            }
        };

        let total = files.len();
        let mut matched = 0usize;
        let mut indexed = 0usize;

        for (path, size) in files {
            if seen.contains(&path) {
                continue;
            }
            if !self.matches_file_patterns(&path) {
                continue;
            }
            if !self.should_index_file(&path, size) {
                continue;
            }
            matched += 1;

            if indexed >= MAX_FILES_PER_REPO {
                warn!(
                    "Reached file cap ({}) for {}/{}; remaining matching files skipped",
                    MAX_FILES_PER_REPO, owner, repo_name
                );
                break;
            }

            if let Some(doc) = self.get_file(owner, repo_name, &path).await? {
                seen.insert(path);
                documents.extend(self.chunk_document(&doc));
                indexed += 1;
            }
        }

        info!(
            "Tree walk for {}/{}: {} tree entries, {} matched patterns, {} indexed",
            owner, repo_name, total, matched, indexed
        );
        Ok(documents)
    }

    async fn get_readme(&self, owner: &str, repo: &str) -> Result<Option<Document>> {
        // Try common README names
        for name in &["README.md", "README.MD", "readme.md", "Readme.md"] {
            if let Some(content) = self.client.get_file_content(owner, repo, name).await? {
                let metadata = DocumentMetadata {
                    source_type: "file".to_string(),
                    source_id: format!("{}/{}/{}", owner, repo, name),
                    repository: format!("{}/{}", owner, repo),
                    title: format!("{}/{} - README", owner, repo),
                    url: format!("https://github.com/{}/{}/blob/main/{}", owner, repo, name),
                    path: Some(name.to_string()),
                    labels: None,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                };

                return Ok(Some(Document {
                    text: content,
                    metadata,
                }));
            }
        }

        Ok(None)
    }

    async fn get_file(&self, owner: &str, repo: &str, path: &str) -> Result<Option<Document>> {
        match self.client.get_file_content(owner, repo, path).await {
            Ok(Some(content)) => {
                let metadata = DocumentMetadata {
                    source_type: "file".to_string(),
                    source_id: format!("{}/{}/{}", owner, repo, path),
                    repository: format!("{}/{}", owner, repo),
                    title: format!("{}/{} - {}", owner, repo, path),
                    url: format!("https://github.com/{}/{}/blob/main/{}", owner, repo, path),
                    path: Some(path.to_string()),
                    labels: None,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                };

                Ok(Some(Document {
                    text: content,
                    metadata,
                }))
            }
            Ok(None) => Ok(None),
            Err(e) => {
                debug!("File not found or error reading {}: {}", path, e);
                Ok(None)
            }
        }
    }

    /// Returns true if `path` matches any of the configured `file_patterns`.
    /// If no patterns are configured, nothing is matched (README is still indexed
    /// separately). Supports the glob forms actually used in config: `**/*.ext`,
    /// `**/Name`, `*.ext`, and exact paths.
    fn matches_file_patterns(&self, path: &str) -> bool {
        self.config
            .file_patterns
            .iter()
            .any(|pattern| Self::glob_matches(path, pattern))
    }

    fn glob_matches(path: &str, pattern: &str) -> bool {
        // `**/` means "at any depth", so match against the tail of the path.
        let tail = pattern.strip_prefix("**/").unwrap_or(pattern);
        let basename = path.rsplit('/').next().unwrap_or(path);

        if let Some(ext) = tail.strip_prefix("*.") {
            // e.g. `*.md` -> file ends with `.md`
            path.ends_with(&format!(".{}", ext))
        } else if tail.contains('*') {
            // Generic single-`*` fallback: match on the prefix/suffix around it.
            match tail.split_once('*') {
                Some((pre, suf)) => basename.starts_with(pre) && basename.ends_with(suf),
                None => false,
            }
        } else if pattern.starts_with("**/") {
            // e.g. `**/Dockerfile` -> match basename at any depth
            basename == tail
        } else {
            // Exact path or exact basename.
            path == pattern || basename == tail
        }
    }

    fn should_index_file(&self, path: &str, size: u64) -> bool {
        // Check size limit
        if size > self.config.max_file_size_kb * 1024 {
            debug!("Skipping {} - too large ({} bytes)", path, size);
            return false;
        }

        // Skip binary files and lock files
        let path_lower = path.to_lowercase();
        if path_lower.ends_with(".lock")
            || path_lower.ends_with(".bin")
            || path_lower.ends_with(".so")
            || path_lower.ends_with(".dylib")
            || path_lower.ends_with(".dll")
            || path_lower.ends_with(".jpg")
            || path_lower.ends_with(".png")
            || path_lower.ends_with(".gif")
            || path_lower.ends_with(".pdf")
        {
            debug!("Skipping {} - binary or lock file", path);
            return false;
        }

        // Skip generated files
        if path.contains("node_modules/")
            || path.contains("target/")
            || path.contains("dist/")
            || path.contains("build/")
            || path.contains(".git/")
        {
            debug!("Skipping {} - generated/dependency directory", path);
            return false;
        }

        true
    }

    fn chunk_document(&self, doc: &Document) -> Vec<Document> {
        let max_chars = MAX_CHUNK_SIZE * CHARS_PER_TOKEN;

        if doc.text.len() <= max_chars {
            return vec![doc.clone()];
        }

        let mut chunks = Vec::new();
        let lines: Vec<&str> = doc.text.lines().collect();
        let mut current_chunk = String::new();
        let mut chunk_num = 0;

        for line in lines {
            if current_chunk.len() + line.len() + 1 > max_chars {
                // Save current chunk
                if !current_chunk.is_empty() {
                    let mut metadata = doc.metadata.clone();
                    metadata.title = format!("{} (chunk {})", metadata.title, chunk_num + 1);

                    chunks.push(Document {
                        text: current_chunk.clone(),
                        metadata,
                    });

                    chunk_num += 1;
                    current_chunk.clear();
                }
            }

            current_chunk.push_str(line);
            current_chunk.push('\n');
        }

        // Add remaining content
        if !current_chunk.is_empty() {
            let mut metadata = doc.metadata.clone();
            if chunk_num > 0 {
                metadata.title = format!("{} (chunk {})", metadata.title, chunk_num + 1);
            }

            chunks.push(Document {
                text: current_chunk,
                metadata,
            });
        }

        chunks
    }

    pub fn matches_patterns(&self, repo_name: &str) -> bool {
        // Check include patterns
        let included = self.config.include_patterns.is_empty()
            || self
                .config
                .include_patterns
                .iter()
                .any(|pattern| self.matches_pattern(repo_name, pattern));

        if !included {
            return false;
        }

        // Check exclude patterns
        let excluded = self
            .config
            .exclude_patterns
            .iter()
            .any(|pattern| self.matches_pattern(repo_name, pattern));

        !excluded
    }

    fn matches_pattern(&self, text: &str, pattern: &str) -> bool {
        if pattern.starts_with('*') && pattern.ends_with('*') {
            let core = &pattern[1..pattern.len() - 1];
            text.contains(core)
        } else if pattern.starts_with('*') {
            text.ends_with(&pattern[1..])
        } else if pattern.ends_with('*') {
            text.starts_with(&pattern[..pattern.len() - 1])
        } else {
            text == pattern
        }
    }
}
