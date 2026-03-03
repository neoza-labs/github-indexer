pub mod discussions;
pub mod issues;
pub mod pull_requests;
pub mod repository;
pub mod wiki;

pub use discussions::DiscussionsIndexer;
pub use issues::IssuesIndexer;
pub use pull_requests::PullRequestsIndexer;
pub use repository::RepositoryIndexer;
pub use wiki::WikiIndexer;
