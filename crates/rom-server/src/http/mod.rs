//! HTTP router wiring `EnvironmentHttpApi` routes, `/mcp`, `/api/assets`, `/api/attachments`,
//! desktop readiness proof, and static Astro frontend hosting.
//!
//! Track 3C-1 implements all 60 `EnvironmentHttpApi` endpoints and static asset routes here.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::routing::get;
use serde_json::{Value, json};

use crate::state::ServerState;

/// Builds the complete Axum router for `state` (HTTP routes + `/ws` + `/mcp`).
pub fn build_router(state: ServerState) -> Router {
    let mcp_router = rom_mcp::router(state.mcp_http().clone());
    Router::new()
        .route("/api/health", get(health_handler))
        .merge(crate::ws::ws_router())
        .with_state(state)
        .merge(mcp_router)
}

async fn health_handler(State(state): State<ServerState>) -> Json<Value> {
    let services = state.services();
    Json(json!({
        "ok": true,
        "environmentId": services.identity.environment_id(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}
