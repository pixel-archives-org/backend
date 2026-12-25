use std::time::Duration;

use axum::{Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::get};
use serde::Serialize;
use tokio::time::timeout;

use crate::AppState;

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Serialize)]
struct LivenessResponse {
    status: &'static str,
}

#[derive(Debug, Serialize)]
struct ReadinessChecks {
    database: bool,
    redis: bool,
}

#[derive(Debug, Serialize)]
struct ReadinessResponse {
    status: &'static str,
    checks: ReadinessChecks,
}

/// Builds the health probe router mounted at `/health`.
///
/// # Returns
///
/// Router exposing `GET /live` and `GET /ready`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/live", get(liveness_handler))
        .route("/ready", get(readiness_handler))
}

async fn liveness_handler() -> impl IntoResponse {
    (StatusCode::OK, Json(LivenessResponse { status: "ok" }))
}

async fn readiness_handler(State(app_state): State<AppState>) -> impl IntoResponse {
    let (is_database_ready, is_redis_ready) =
        tokio::join!(probe_database(&app_state), probe_redis(&app_state),);

    let is_ready = is_database_ready && is_redis_ready;
    let status_code = if is_ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let status_label = if is_ready { "ready" } else { "degraded" };

    (
        status_code,
        Json(ReadinessResponse {
            status: status_label,
            checks: ReadinessChecks {
                database: is_database_ready,
                redis: is_redis_ready,
            },
        }),
    )
}

async fn probe_database(app_state: &AppState) -> bool {
    match timeout(PROBE_TIMEOUT, app_state.db.ping()).await {
        Ok(Ok(())) => true,
        Ok(Err(db_error)) => {
            tracing::warn!(error = %db_error, "Database readiness probe failed");
            false
        }
        Err(_) => {
            tracing::warn!("Database readiness probe timed out");
            false
        }
    }
}

async fn probe_redis(app_state: &AppState) -> bool {
    match timeout(PROBE_TIMEOUT, app_state.cache.redis.ping()).await {
        Ok(Ok(())) => true,
        Ok(Err(redis_error)) => {
            tracing::warn!(error = %redis_error, "Redis readiness probe failed");
            false
        }
        Err(_) => {
            tracing::warn!("Redis readiness probe timed out");
            false
        }
    }
}
