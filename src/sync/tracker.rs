use crate::models::IndexedItem;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::{debug, info};
use uuid::Uuid;

pub struct SyncTracker {
    pool: PgPool,
}

impl SyncTracker {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn has_changed(
        &self,
        item_type: &str,
        source_id: &str,
        content: &str,
    ) -> Result<bool> {
        let content_hash = self.calculate_hash(content);

        let existing: Option<String> = sqlx::query_scalar(
            "SELECT content_hash FROM indexed_items WHERE item_type = $1 AND source_id = $2",
        )
        .bind(item_type)
        .bind(source_id)
        .fetch_optional(&self.pool)
        .await
        .context("Failed to query existing item")?;

        match existing {
            Some(existing_hash) => Ok(existing_hash != content_hash),
            None => Ok(true), // New item, always index
        }
    }

    pub async fn record_indexed(
        &self,
        item_type: String,
        source_id: String,
        repository: String,
        path: Option<String>,
        content: &str,
        metadata: serde_json::Value,
    ) -> Result<()> {
        let content_hash = self.calculate_hash(content);
        let id = Uuid::new_v4();
        let now = Utc::now();

        sqlx::query(
            r#"
            INSERT INTO indexed_items
            (id, item_type, source_id, repository, path, content_hash, last_indexed_at, metadata)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (item_type, source_id)
            DO UPDATE SET
                content_hash = EXCLUDED.content_hash,
                last_indexed_at = EXCLUDED.last_indexed_at,
                metadata = EXCLUDED.metadata
            "#,
        )
        .bind(id)
        .bind(&item_type)
        .bind(&source_id)
        .bind(&repository)
        .bind(&path)
        .bind(&content_hash)
        .bind(now)
        .bind(&metadata)
        .execute(&self.pool)
        .await
        .context("Failed to record indexed item")?;

        debug!(
            "Recorded indexed item: {} - {} in {}",
            item_type, source_id, repository
        );
        Ok(())
    }

    pub async fn get_last_sync(&self, repository: &str) -> Result<Option<DateTime<Utc>>> {
        let result: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT MAX(last_indexed_at) FROM indexed_items WHERE repository = $1",
        )
        .bind(repository)
        .fetch_optional(&self.pool)
        .await
        .context("Failed to get last sync time")?;

        Ok(result)
    }

    pub async fn get_stats(&self) -> Result<IndexingStats> {
        let repositories_indexed: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT repository) FROM indexed_items",
        )
        .fetch_one(&self.pool)
        .await
        .context("Failed to count repositories")?;

        let files_indexed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM indexed_items WHERE item_type = 'file'",
        )
        .fetch_one(&self.pool)
        .await
        .context("Failed to count files")?;

        let issues_indexed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM indexed_items WHERE item_type = 'issue'",
        )
        .fetch_one(&self.pool)
        .await
        .context("Failed to count issues")?;

        let pull_requests_indexed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM indexed_items WHERE item_type = 'pull_request'",
        )
        .fetch_one(&self.pool)
        .await
        .context("Failed to count pull requests")?;

        let discussions_indexed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM indexed_items WHERE item_type = 'discussion'",
        )
        .fetch_one(&self.pool)
        .await
        .context("Failed to count discussions")?;

        let wiki_pages_indexed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM indexed_items WHERE item_type = 'wiki'",
        )
        .fetch_one(&self.pool)
        .await
        .context("Failed to count wiki pages")?;

        let total_documents: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM indexed_items")
            .fetch_one(&self.pool)
            .await
            .context("Failed to count total documents")?;

        Ok(IndexingStats {
            repositories_indexed: repositories_indexed as u64,
            files_indexed: files_indexed as u64,
            issues_indexed: issues_indexed as u64,
            pull_requests_indexed: pull_requests_indexed as u64,
            discussions_indexed: discussions_indexed as u64,
            wiki_pages_indexed: wiki_pages_indexed as u64,
            total_documents: total_documents as u64,
        })
    }

    pub async fn get_items_for_repository(&self, repository: &str) -> Result<Vec<IndexedItem>> {
        let items = sqlx::query_as::<_, IndexedItem>(
            "SELECT * FROM indexed_items WHERE repository = $1 ORDER BY last_indexed_at DESC",
        )
        .bind(repository)
        .fetch_all(&self.pool)
        .await
        .context("Failed to fetch indexed items")?;

        Ok(items)
    }

    pub async fn delete_stale_items(&self, repository: &str, cutoff: DateTime<Utc>) -> Result<u64> {
        let result = sqlx::query(
            "DELETE FROM indexed_items WHERE repository = $1 AND last_indexed_at < $2",
        )
        .bind(repository)
        .bind(cutoff)
        .execute(&self.pool)
        .await
        .context("Failed to delete stale items")?;

        let deleted = result.rows_affected();
        if deleted > 0 {
            info!("Deleted {} stale items from {}", deleted, repository);
        }

        Ok(deleted)
    }

    fn calculate_hash(&self, content: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        hex::encode(hasher.finalize())
    }
}

#[derive(Debug)]
pub struct IndexingStats {
    pub repositories_indexed: u64,
    pub files_indexed: u64,
    pub issues_indexed: u64,
    pub pull_requests_indexed: u64,
    pub discussions_indexed: u64,
    pub wiki_pages_indexed: u64,
    pub total_documents: u64,
}
