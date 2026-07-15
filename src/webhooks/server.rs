use crate::config::WebhookConfig;
use crate::scheduler::IndexingScheduler;
use anyhow::{Context, Result};
use axum::{
    body::Bytes,
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
    routing::post,
    Router,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{error, info, warn};

type HmacSha256 = Hmac<Sha256>;

/// How long a processed `X-GitHub-Delivery` ID is remembered for replay protection.
const DELIVERY_CACHE_TTL: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub struct WebhookState {
    scheduler: Arc<IndexingScheduler>,
    secret: String,
    /// Recently processed `X-GitHub-Delivery` IDs, mapped to when they were first
    /// seen. Used to drop replays of a captured, correctly-signed payload.
    seen_deliveries: Arc<Mutex<HashMap<String, Instant>>>,
}

#[derive(Debug, Deserialize, Serialize)]
struct WebhookPayload {
    action: Option<String>,
    repository: RepositoryPayload,
    #[serde(flatten)]
    extra: serde_json::Value,
}

#[derive(Debug, Deserialize, Serialize)]
struct RepositoryPayload {
    full_name: String,
    owner: OwnerPayload,
    name: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct OwnerPayload {
    login: String,
}

#[derive(Debug, Serialize)]
struct WebhookResponse {
    success: bool,
    message: String,
}

pub struct WebhookServer {
    config: WebhookConfig,
    scheduler: Arc<IndexingScheduler>,
}

impl WebhookServer {
    pub fn new(config: WebhookConfig, scheduler: IndexingScheduler) -> Self {
        Self {
            config,
            scheduler: Arc::new(scheduler),
        }
    }

    pub async fn run(self) -> Result<()> {
        if !self.config.enabled {
            info!("Webhook server disabled");
            return Ok(());
        }

        let state = WebhookState {
            scheduler: self.scheduler.clone(),
            secret: self.config.secret.clone(),
            seen_deliveries: Arc::new(Mutex::new(HashMap::new())),
        };

        let app = Router::new()
            .route("/webhook", post(handle_webhook))
            .route("/health", axum::routing::get(health_check))
            .with_state(state);

        let addr = format!("0.0.0.0:{}", self.config.port);
        info!("Starting webhook server on {}", addr);

        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .context("Failed to bind webhook server")?;

        axum::serve(listener, app)
            .await
            .context("Webhook server failed")?;

        Ok(())
    }
}

async fn health_check() -> impl IntoResponse {
    (StatusCode::OK, "OK")
}

async fn handle_webhook(
    State(state): State<WebhookState>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    // Verify signature against the RAW request body bytes, exactly as GitHub signs them.
    match headers.get("x-hub-signature-256") {
        Some(signature) => {
            let signature_str = match signature.to_str() {
                Ok(s) => s,
                Err(e) => {
                    warn!("Invalid signature header: {}", e);
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(WebhookResponse {
                            success: false,
                            message: "Invalid signature header".to_string(),
                        }),
                    );
                }
            };

            if !verify_signature(&state.secret, signature_str, &body) {
                warn!("Invalid webhook signature");
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(WebhookResponse {
                        success: false,
                        message: "Invalid signature".to_string(),
                    }),
                );
            }
        }
        None => {
            warn!("Missing signature header");
            return (
                StatusCode::UNAUTHORIZED,
                Json(WebhookResponse {
                    success: false,
                    message: "Missing signature".to_string(),
                }),
            );
        }
    }

    // Replay protection: once the signature is verified, drop a delivery ID we've
    // already handled within the TTL window. GitHub sends a unique X-GitHub-Delivery
    // UUID per delivery, so a captured-and-replayed signed payload reuses it. There
    // is no timestamp header to check freshness against, so this only covers replays
    // within DELIVERY_CACHE_TTL — acceptable here since reindexing is idempotent.
    if let Some(delivery_id) = headers
        .get("x-github-delivery")
        .and_then(|h| h.to_str().ok())
    {
        let mut seen = state
            .seen_deliveries
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        seen.retain(|_, first_seen| now.duration_since(*first_seen) < DELIVERY_CACHE_TTL);
        if seen.insert(delivery_id.to_string(), now).is_some() {
            warn!(
                "Ignoring duplicate webhook delivery {} (possible replay)",
                delivery_id
            );
            return (
                StatusCode::OK,
                Json(WebhookResponse {
                    success: true,
                    message: "Duplicate delivery ignored".to_string(),
                }),
            );
        }
    }

    // Parse the payload only after the signature has been verified.
    let payload: WebhookPayload = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(e) => {
            warn!("Failed to parse webhook payload: {}", e);
            return (
                StatusCode::BAD_REQUEST,
                Json(WebhookResponse {
                    success: false,
                    message: "Invalid payload".to_string(),
                }),
            );
        }
    };

    // Get event type
    let event_type = headers
        .get("x-github-event")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("unknown");

    info!(
        "Received webhook event: {} for repository {}",
        event_type, payload.repository.full_name
    );

    // Handle different event types
    let should_reindex = match event_type {
        "push" => true,
        "issues" => matches!(
            payload.action.as_deref(),
            Some("opened") | Some("edited") | Some("closed")
        ),
        "pull_request" => matches!(
            payload.action.as_deref(),
            Some("opened") | Some("edited") | Some("closed") | Some("merged")
        ),
        "discussion" => matches!(
            payload.action.as_deref(),
            Some("created") | Some("edited") | Some("answered")
        ),
        _ => {
            info!("Ignoring event type: {}", event_type);
            false
        }
    };

    if should_reindex {
        let owner = payload.repository.owner.login.clone();
        let repo = payload.repository.name.clone();

        // Trigger re-indexing in background
        let scheduler = state.scheduler.clone();
        tokio::spawn(async move {
            info!("Triggering re-index for {}/{}", owner, repo);
            if let Err(e) = scheduler.sync_repository(&owner, &repo).await {
                error!("Failed to re-index {}/{}: {}", owner, repo, e);
            } else {
                info!("Successfully re-indexed {}/{}", owner, repo);
            }
        });

        (
            StatusCode::OK,
            Json(WebhookResponse {
                success: true,
                message: format!("Re-indexing triggered for {}", payload.repository.full_name),
            }),
        )
    } else {
        (
            StatusCode::OK,
            Json(WebhookResponse {
                success: true,
                message: "Event acknowledged, no action needed".to_string(),
            }),
        )
    }
}

/// Verify GitHub's `x-hub-signature-256` header against the raw request body.
/// GitHub computes `HMAC-SHA256(secret, raw_body)` and sends it hex-encoded, prefixed
/// with `sha256=`. We use HMAC's built-in `verify_slice`, which is a constant-time
/// comparison, to avoid timing side channels.
fn verify_signature(secret: &str, signature: &str, body: &[u8]) -> bool {
    let signature = signature.strip_prefix("sha256=").unwrap_or(signature);

    let expected = match hex::decode(signature) {
        Ok(bytes) => bytes,
        Err(_) => {
            warn!("Signature is not valid hex");
            return false;
        }
    };

    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(m) => m,
        Err(e) => {
            warn!("Failed to create HMAC: {}", e);
            return false;
        }
    };

    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_known_signature() {
        // Canonical GitHub example vector.
        let secret = "It's a Secret to Everybody";
        let body = b"Hello, World!";
        let signature = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";

        assert!(verify_signature(secret, signature, body));
        // Works with or without the `sha256=` prefix.
        assert!(verify_signature(
            secret,
            "757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17",
            body
        ));
    }

    #[test]
    fn rejects_wrong_secret_body_or_garbage() {
        let secret = "It's a Secret to Everybody";
        let body = b"Hello, World!";
        let signature = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";

        assert!(!verify_signature("wrong-secret", signature, body));
        assert!(!verify_signature(secret, signature, b"tampered body"));
        assert!(!verify_signature(secret, "sha256=notvalidhex", body));
    }
}
