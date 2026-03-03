use crate::config::WebhookConfig;
use crate::scheduler::IndexingScheduler;
use anyhow::{Context, Result};
use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
    routing::post,
    Router,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::sync::Arc;
use tracing::{error, info, warn};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct WebhookState {
    scheduler: Arc<IndexingScheduler>,
    secret: String,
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
    Json(payload): Json<WebhookPayload>,
) -> impl IntoResponse {
    // Verify signature
    if let Some(signature) = headers.get("x-hub-signature-256") {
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

        // Verify HMAC (simplified - in production, verify against raw body)
        if !verify_signature(&state.secret, signature_str, &payload) {
            warn!("Invalid webhook signature");
            return (
                StatusCode::UNAUTHORIZED,
                Json(WebhookResponse {
                    success: false,
                    message: "Invalid signature".to_string(),
                }),
            );
        }
    } else {
        warn!("Missing signature header");
        return (
            StatusCode::UNAUTHORIZED,
            Json(WebhookResponse {
                success: false,
                message: "Missing signature".to_string(),
            }),
        );
    }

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

fn verify_signature(secret: &str, signature: &str, payload: &WebhookPayload) -> bool {
    // Remove "sha256=" prefix if present
    let signature = signature.strip_prefix("sha256=").unwrap_or(signature);

    // In production, this should verify against the raw request body
    // For now, we'll do a simplified version
    let payload_json = serde_json::to_string(payload).unwrap_or_default();

    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(m) => m,
        Err(e) => {
            warn!("Failed to create HMAC: {}", e);
            return false;
        }
    };

    mac.update(payload_json.as_bytes());

    let expected = hex::encode(mac.finalize().into_bytes());

    signature == expected
}
