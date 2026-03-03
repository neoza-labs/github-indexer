use crate::config::RepositoryConfig;
use crate::github::GitHubClient;
use crate::models::{Document, DocumentMetadata, Repository};
use anyhow::Result;
use chrono::Utc;
use tracing::{debug, info, warn};

const MAX_CHUNK_SIZE: usize = 1000; // tokens approximation
const CHARS_PER_TOKEN: usize = 4; // rough estimate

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

        // Index README
        if let Some(readme) = self.get_readme(owner, repo_name).await? {
            documents.push(readme);
        }

        // Index CONTRIBUTING.md
        if let Some(contributing) = self.get_file(owner, repo_name, "CONTRIBUTING.md").await? {
            documents.push(contributing);
        }

        // Index docs directory
        let docs = self.index_directory(owner, repo_name, "docs", repo).await?;
        documents.extend(docs);

        // Index code files based on patterns
        let code_docs = self.index_code_files(owner, repo_name, repo).await?;
        documents.extend(code_docs);

        info!(
            "Indexed {} documents from repository {}",
            documents.len(),
            repo.full_name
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

    fn index_directory<'a>(
        &'a self,
        owner: &'a str,
        repo_name: &'a str,
        dir_path: &'a str,
        repo: &'a Repository,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<Document>>> + Send + 'a>> {
        Box::pin(async move {
        let mut documents = Vec::new();

        let contents = match self.client.get_repository_content(owner, repo_name, dir_path).await {
            Ok(c) => c,
            Err(e) => {
                debug!("Directory {} not found or error: {}", dir_path, e);
                return Ok(documents);
            }
        };

        for item in contents {
            if item.r#type == "file" {
                // Check if file matches patterns and size limits
                if self.should_index_file(&item.path, item.size) {
                    if let Some(doc) = self.get_file(owner, repo_name, &item.path).await? {
                        // Chunk large files
                        let chunks = self.chunk_document(&doc);
                        documents.extend(chunks);
                    }
                }
            } else if item.r#type == "dir" {
                // Recursively index subdirectories
                let subdocs = self.index_directory(owner, repo_name, &item.path, repo).await?;
                documents.extend(subdocs);
            }
        }

        Ok(documents)
        })
    }

    async fn index_code_files(&self, owner: &str, repo_name: &str, _repo: &Repository) -> Result<Vec<Document>> {
        let mut documents = Vec::new();

        // Index specific file patterns from config
        for pattern in &self.config.file_patterns {
            // For now, we'll index common documentation files in root and src/
            // A full pattern matching implementation would require tree traversal
            let paths = self.expand_pattern(pattern);

            for path in paths {
                if let Some(doc) = self.get_file(owner, repo_name, &path).await? {
                    let chunks = self.chunk_document(&doc);
                    documents.extend(chunks);
                }
            }
        }

        Ok(documents)
    }

    fn expand_pattern(&self, _pattern: &str) -> Vec<String> {
        // Simplified pattern expansion - in production, use proper glob matching
        let paths: Vec<String> = vec![
            "README.md",
            "CONTRIBUTING.md",
            "CHANGELOG.md",
            "LICENSE.md",
            "docs/README.md",
            "docs/getting-started.md",
            "docs/architecture.md",
            "Dockerfile",
            "docker/Dockerfile",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        paths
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
