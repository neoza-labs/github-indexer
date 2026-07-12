use crate::config::EmbeddingConfig;
use crate::models::{Document, DocumentMetadata};
use anyhow::{Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tracing::{debug, info, warn};

/// Request body for `POST {service_url}/embed/batch`.
/// Matches embedding-service's contract: `{ documents: [{ text, metadata }], collection }`.
#[derive(Debug, Serialize)]
struct BatchEmbedRequest {
    documents: Vec<EmbedDocument>,
    collection: String,
}

#[derive(Debug, Serialize)]
struct EmbedDocument {
    text: String,
    // Arbitrary JSON metadata; embedding-service accepts any object shape.
    metadata: DocumentMetadata,
}

/// Response from `/embed/batch`: `{ success: bool, message: string|null, documents: int }`.
#[derive(Debug, Deserialize)]
struct BatchEmbedResponse {
    success: bool,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    documents: u64,
}

#[derive(Clone)]
pub struct EmbeddingClient {
    client: Client,
    config: EmbeddingConfig,
}

impl EmbeddingClient {
    pub fn new(config: EmbeddingConfig) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("Failed to build HTTP client")?;

        Ok(Self { client, config })
    }

    pub async fn batch_embed(&self, documents: Vec<Document>, collection: &str) -> Result<()> {
        if documents.is_empty() {
            return Ok(());
        }

        info!("Batch embedding {} documents", documents.len());

        // Process in batches
        for chunk in documents.chunks(self.config.batch_size) {
            let embed_docs: Vec<EmbedDocument> = chunk
                .iter()
                .map(|doc| EmbedDocument {
                    text: doc.text.clone(),
                    metadata: doc.metadata.clone(),
                })
                .collect();

            let request = BatchEmbedRequest {
                documents: embed_docs,
                collection: collection.to_string(),
            };

            let url = format!("{}/embed/batch", self.config.service_url);

            for attempt in 1..=self.config.retry_attempts {
                match self.client.post(&url).json(&request).send().await {
                    Ok(response) => {
                        let status = response.status();
                        if status.is_success() {
                            match response.json::<BatchEmbedResponse>().await {
                                Ok(body) if body.success => {
                                    debug!(
                                        "Embedded batch of {} documents ({} accepted)",
                                        chunk.len(),
                                        body.documents
                                    );
                                    break;
                                }
                                Ok(body) => {
                                    warn!(
                                        "Embedding service reported failure: {}",
                                        body.message.unwrap_or_else(|| "no message".to_string())
                                    );
                                }
                                Err(e) => {
                                    warn!("Failed to parse batch embedding response: {}", e);
                                }
                            }
                        } else {
                            let body = response.text().await.unwrap_or_default();
                            warn!(
                                "Batch embedding service returned error {}: {}",
                                status, body
                            );
                        }
                    }
                    Err(e) => {
                        warn!("Batch embedding request failed (attempt {}): {}", attempt, e);
                    }
                }

                if attempt < self.config.retry_attempts {
                    tokio::time::sleep(Duration::from_secs(2u64.pow(attempt - 1))).await;
                } else {
                    anyhow::bail!(
                        "Failed to embed batch after {} attempts",
                        self.config.retry_attempts
                    );
                }
            }
        }

        info!("Successfully embedded all {} documents", documents.len());
        Ok(())
    }

    pub async fn health_check(&self) -> Result<bool> {
        let url = format!("{}/health", self.config.service_url);

        match self.client.get(&url).send().await {
            Ok(response) => Ok(response.status().is_success()),
            Err(e) => {
                warn!("Health check failed: {}", e);
                Ok(false)
            }
        }
    }
}
