use crate::models::{Content, Discussion, Issue, PullRequest, Repository, WikiPage};
use anyhow::{Context, Result};
use governor::{Quota, RateLimiter as GovernorRateLimiter, clock::DefaultClock, state::direct::NotKeyed};
use nonzero_ext::nonzero;
use octocrab::{Octocrab, Page};
use serde::Deserialize;
use std::sync::Arc;
use tracing::{debug, info, warn};

/// Minimal shape of the GitHub Git Trees API response
/// (`GET /repos/{owner}/{repo}/git/trees/{sha}?recursive=1`).
#[derive(Debug, Deserialize)]
struct GitTree {
    tree: Vec<GitTreeEntry>,
    #[serde(default)]
    truncated: bool,
}

#[derive(Debug, Deserialize)]
struct GitTreeEntry {
    path: String,
    #[serde(rename = "type")]
    entry_type: String,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Clone)]
pub struct GitHubClient {
    octocrab: Arc<Octocrab>,
    rate_limiter: Arc<GovernorRateLimiter<NotKeyed, governor::state::InMemoryState, DefaultClock>>,
}

impl GitHubClient {
    pub fn new(token: String, requests_per_hour: u32) -> Result<Self> {
        let octocrab = Octocrab::builder()
            .personal_token(token)
            .build()
            .context("Failed to build Octocrab client")?;

        // Convert requests per hour to requests per second for the rate limiter
        let quota = Quota::per_hour(std::num::NonZeroU32::new(requests_per_hour).unwrap_or(nonzero!(4000u32)));
        let rate_limiter = Arc::new(GovernorRateLimiter::direct(quota));

        Ok(Self {
            octocrab: Arc::new(octocrab),
            rate_limiter,
        })
    }

    async fn wait_for_rate_limit(&self) {
        self.rate_limiter.until_ready().await;
    }

    pub async fn list_repositories(&self, org: &str) -> Result<Vec<Repository>> {
        info!("Listing repositories for organization: {}", org);
        self.wait_for_rate_limit().await;

        let mut all_repos = Vec::new();
        let mut page = 1u32;

        loop {
            let repos: Page<octocrab::models::Repository> = self
                .octocrab
                .orgs(org)
                .list_repos()
                .per_page(100)
                .page(page)
                .send()
                .await
                .context(format!("Failed to list repositories for org: {}", org))?;

            if repos.items.is_empty() {
                break;
            }

            for repo in repos.items {
                let name = repo.name.clone();
                all_repos.push(Repository {
                    id: repo.id.0,
                    name: repo.name,
                    full_name: repo.full_name.unwrap_or_default(),
                    description: repo.description,
                    default_branch: repo.default_branch.unwrap_or_else(|| "main".to_string()),
                    html_url: repo.html_url.map(|u| u.to_string()).unwrap_or_else(|| format!("https://github.com/{}", name)),
                    updated_at: repo.updated_at.unwrap_or_else(|| repo.created_at.unwrap_or_else(|| chrono::Utc::now())),
                });
            }

            page += 1;
            self.wait_for_rate_limit().await;
        }

        info!("Found {} repositories for {}", all_repos.len(), org);
        Ok(all_repos)
    }

    pub async fn get_repository_content(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
    ) -> Result<Vec<Content>> {
        debug!("Getting repository content: {}/{} - {}", owner, repo, path);
        self.wait_for_rate_limit().await;

        match self
            .octocrab
            .repos(owner, repo)
            .get_content()
            .path(path)
            .send()
            .await
        {
            Ok(contents) => {
                let items = contents
                    .items
                    .into_iter()
                    .map(|c| Content {
                        name: c.name,
                        path: c.path,
                        sha: c.sha,
                        size: c.size.max(0) as u64,
                        content: c.content,
                        encoding: c.encoding,
                        r#type: c.r#type,
                    })
                    .collect();
                Ok(items)
            }
            Err(e) => {
                debug!("No content at {}/{} - {}: {}", owner, repo, path, e);
                Ok(Vec::new())
            }
        }
    }

    /// List every blob (file) in the default branch tree via the Git Trees API.
    /// Returns `(path, size_in_bytes)` pairs. Uses `recursive=1` for a single-call walk;
    /// GitHub truncates very large trees, which we log rather than fail on.
    pub async fn list_tree_files(
        &self,
        owner: &str,
        repo: &str,
        branch: &str,
    ) -> Result<Vec<(String, u64)>> {
        info!("Listing tree files for {}/{} (branch: {})", owner, repo, branch);
        self.wait_for_rate_limit().await;

        let route = format!("/repos/{}/{}/git/trees/{}?recursive=1", owner, repo, branch);
        let tree: GitTree = self
            .octocrab
            .get(&route, None::<&()>)
            .await
            .context(format!("Failed to list tree for {}/{}", owner, repo))?;

        if tree.truncated {
            warn!(
                "Git tree for {}/{} was truncated by GitHub; some files may be omitted",
                owner, repo
            );
        }

        let files: Vec<(String, u64)> = tree
            .tree
            .into_iter()
            .filter(|e| e.entry_type == "blob")
            .map(|e| (e.path, e.size.unwrap_or(0)))
            .collect();

        info!("Found {} files in tree for {}/{}", files.len(), owner, repo);
        Ok(files)
    }

    pub async fn list_issues(&self, owner: &str, repo: &str, state: &str) -> Result<Vec<Issue>> {
        info!("Listing issues for {}/{} (state: {})", owner, repo, state);
        self.wait_for_rate_limit().await;

        let mut all_issues = Vec::new();
        let mut page = 1u32;

        loop {
            let issues_page = self
                .octocrab
                .issues(owner, repo)
                .list()
                .state(match state {
                    "open" => octocrab::params::State::Open,
                    "closed" => octocrab::params::State::Closed,
                    _ => octocrab::params::State::All,
                })
                .per_page(100)
                .page(page)
                .send()
                .await
                .context(format!("Failed to list issues for {}/{}", owner, repo))?;

            if issues_page.items.is_empty() {
                break;
            }

            for issue in issues_page.items {
                // Skip pull requests (they appear in issues API)
                if issue.pull_request.is_some() {
                    continue;
                }

                all_issues.push(Issue {
                    id: issue.id.0,
                    number: issue.number,
                    title: issue.title,
                    body: issue.body,
                    state: format!("{:?}", issue.state), // Convert IssueState to string
                    html_url: issue.html_url.to_string(),
                    created_at: issue.created_at,
                    updated_at: issue.updated_at,
                    closed_at: issue.closed_at,
                    labels: issue.labels.iter().map(|l| l.name.clone()).collect(),
                    assignees: issue
                        .assignees
                        .iter()
                        .map(|a| a.login.clone())
                        .collect(),
                });
            }

            page += 1;
            self.wait_for_rate_limit().await;
        }

        info!("Found {} issues for {}/{}", all_issues.len(), owner, repo);
        Ok(all_issues)
    }

    pub async fn list_pull_requests(
        &self,
        owner: &str,
        repo: &str,
        state: &str,
    ) -> Result<Vec<PullRequest>> {
        info!(
            "Listing pull requests for {}/{} (state: {})",
            owner, repo, state
        );
        self.wait_for_rate_limit().await;

        let mut all_prs = Vec::new();
        let mut page = 1u32;

        loop {
            let prs_page = self
                .octocrab
                .pulls(owner, repo)
                .list()
                .state(match state {
                    "open" => octocrab::params::State::Open,
                    "closed" => octocrab::params::State::Closed,
                    _ => octocrab::params::State::All,
                })
                .per_page(100)
                .page(page)
                .send()
                .await
                .context(format!(
                    "Failed to list pull requests for {}/{}",
                    owner, repo
                ))?;

            if prs_page.items.is_empty() {
                break;
            }

            for pr in prs_page.items {
                all_prs.push(PullRequest {
                    id: pr.id.0,
                    number: pr.number,
                    title: pr.title.unwrap_or_default(),
                    body: pr.body,
                    state: pr.state.map(|s| format!("{:?}", s)).unwrap_or_else(|| "unknown".to_string()),
                    html_url: pr.html_url.map(|u| u.to_string()).unwrap_or_default(),
                    created_at: pr.created_at.unwrap_or_else(|| chrono::Utc::now()),
                    updated_at: pr.updated_at.unwrap_or_else(|| chrono::Utc::now()),
                    merged_at: pr.merged_at,
                    diff_url: pr.diff_url.map(|u| u.to_string()).unwrap_or_default(),
                });
            }

            page += 1;
            self.wait_for_rate_limit().await;
        }

        info!(
            "Found {} pull requests for {}/{}",
            all_prs.len(),
            owner,
            repo
        );
        Ok(all_prs)
    }

    pub async fn get_discussions(&self, owner: &str, repo: &str) -> Result<Vec<Discussion>> {
        warn!(
            "GitHub Discussions API not yet implemented in octocrab, skipping {}/{}",
            owner, repo
        );
        // Note: GitHub Discussions require GraphQL API
        // This would need a custom GraphQL query implementation
        Ok(Vec::new())
    }

    pub async fn get_wiki_pages(&self, owner: &str, repo: &str) -> Result<Vec<WikiPage>> {
        warn!(
            "GitHub Wiki API requires git clone, not implemented yet for {}/{}",
            owner, repo
        );
        // Note: Wiki pages need to be cloned as a git repository
        // Format: https://github.com/owner/repo.wiki.git
        Ok(Vec::new())
    }

    pub async fn get_file_content(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
    ) -> Result<Option<String>> {
        self.wait_for_rate_limit().await;

        match self
            .octocrab
            .repos(owner, repo)
            .get_content()
            .path(path)
            .send()
            .await
        {
            Ok(contents) => {
                // A file path returns a single item; a directory returns many (skip those).
                match contents.items.into_iter().next() {
                    Some(item) if item.r#type == "file" => {
                        // `decoded_content` base64-decodes the blob returned by the contents API.
                        match item.decoded_content() {
                            Some(text) => Ok(Some(text)),
                            None => {
                                debug!("No decodable content for {}/{} - {}", owner, repo, path);
                                Ok(None)
                            }
                        }
                    }
                    _ => Ok(None),
                }
            }
            Err(e) => {
                debug!("File not found {}/{} - {}: {}", owner, repo, path, e);
                Ok(None)
            }
        }
    }
}
