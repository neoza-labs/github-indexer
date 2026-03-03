use crate::config::Config;
use crate::embedding::EmbeddingClient;
use crate::github::GitHubClient;
use crate::scheduler::IndexingScheduler;
use crate::webhooks::WebhookServer;
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use sqlx::postgres::PgPoolOptions;
use tracing::{info, Level};

#[derive(Parser)]
#[command(name = "github-indexer")]
#[command(about = "GitHub indexing service for RAG system", long_about = None)]
pub struct Cli {
    #[arg(short, long, default_value = "config.yaml")]
    config: String,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Run a full synchronization of all configured organizations
    FullSync,

    /// Run an incremental synchronization
    IncrementalSync,

    /// Index a specific repository
    IndexRepo {
        /// Repository in format owner/repo
        repository: String,
    },

    /// Start the webhook server
    WebhookServer,

    /// Show indexing statistics
    Stats,

    /// Run health checks on dependencies
    HealthCheck,
}

impl Cli {
    pub async fn run(self) -> Result<()> {
        // Initialize tracing
        tracing_subscriber::fmt()
            .with_max_level(Level::INFO)
            .with_target(false)
            .with_thread_ids(false)
            .init();

        // Load configuration
        let config = Config::from_file(&self.config)
            .context(format!("Failed to load config from {}", self.config))?;

        // Initialize database pool
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect(&config.database.url)
            .await
            .context("Failed to connect to database")?;

        // Run migrations
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .context("Failed to run database migrations")?;

        // Initialize clients
        let github_client = GitHubClient::new(
            config.github.token.clone(),
            config.github.rate_limit.requests_per_hour,
        )
        .context("Failed to create GitHub client")?;

        let embedding_client = EmbeddingClient::new(config.embedding.clone())
            .context("Failed to create embedding client")?;

        let scheduler = IndexingScheduler::new(
            config.clone(),
            github_client,
            embedding_client.clone(),
            pool.clone(),
        );

        match self.command {
            Commands::FullSync => {
                info!("Running full synchronization");
                scheduler.run_full_sync().await?;
            }

            Commands::IncrementalSync => {
                info!("Running incremental synchronization");
                scheduler.run_incremental_sync().await?;
            }

            Commands::IndexRepo { repository } => {
                let parts: Vec<&str> = repository.split('/').collect();
                if parts.len() != 2 {
                    anyhow::bail!("Repository must be in format owner/repo");
                }

                info!("Indexing repository: {}", repository);
                scheduler.sync_repository(parts[0], parts[1]).await?;
            }

            Commands::WebhookServer => {
                info!("Starting webhook server");
                let webhook_server = WebhookServer::new(config.webhooks.clone(), scheduler);
                webhook_server.run().await?;
            }

            Commands::Stats => {
                use crate::sync::SyncTracker;
                let tracker = SyncTracker::new(pool);
                let stats = tracker.get_stats().await?;

                println!("\n=== GitHub Indexing Statistics ===");
                println!("Repositories indexed: {}", stats.repositories_indexed);
                println!("Files indexed: {}", stats.files_indexed);
                println!("Issues indexed: {}", stats.issues_indexed);
                println!("Pull requests indexed: {}", stats.pull_requests_indexed);
                println!("Discussions indexed: {}", stats.discussions_indexed);
                println!("Wiki pages indexed: {}", stats.wiki_pages_indexed);
                println!("Total documents: {}", stats.total_documents);
                println!();
            }

            Commands::HealthCheck => {
                println!("Running health checks...\n");

                // Check database
                print!("Database: ");
                match sqlx::query("SELECT 1").execute(&pool).await {
                    Ok(_) => println!("✓ Connected"),
                    Err(e) => println!("✗ Failed: {}", e),
                }

                // Check embedding service
                print!("Embedding service: ");
                match embedding_client.health_check().await {
                    Ok(true) => println!("✓ Healthy"),
                    Ok(false) => println!("✗ Unhealthy"),
                    Err(e) => println!("✗ Failed: {}", e),
                }

                println!();
            }
        }

        Ok(())
    }
}
