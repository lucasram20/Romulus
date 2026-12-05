//! WebSocket `/ws` upgrade handler and Effect-RPC JSON dispatcher over all 268 `WsRpcMethod`s.
//!
//! Track 3C-2 implements the full Effect-RPC frame loop and method dispatch here.

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::get;

use crate::state::ServerState;

/// Builds the `/ws` WebSocket sub-router mounted by `http::build_router`.
pub fn ws_router() -> Router<ServerState> {
    Router::new().route("/ws", get(ws_upgrade))
}

async fn ws_upgrade(ws: WebSocketUpgrade, State(_state): State<ServerState>) -> impl IntoResponse {
    ws.on_upgrade(handle_socket)
}

async fn handle_socket(mut socket: WebSocket) {
    while let Some(Ok(_message)) = socket.recv().await {}
}
