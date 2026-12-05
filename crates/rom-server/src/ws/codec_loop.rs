//! Effect-RPC JSON WebSocket frame loop: batch decoding, per-RPC auth, streaming `Ack`/`Interrupt`
//! cancellation, and single-exit guarantees.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use rom_protocol::catalog::WsRpcMethod;
use rom_protocol::codec::{decode_client_frame, encode_server_frame};
use rom_protocol::frames::{ExitEncoded, FromClientEncoded, FromServerEncoded, RequestId};
use rom_protocol::handshake::ClientCapabilities;
use rom_runtime::auth::{AuthenticatedSession, public_session_id};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::AbortHandle;

use crate::state::ServerState;
use crate::ws::dispatch::{
    authorize_ws_request, dispatch_unary, error_to_exit, interrupt_exit, unknown_method_exit,
};
use crate::ws::streams::{STREAM_ACK_WINDOW, StreamEmitter, run_stream};

const OUTBOUND_CHANNEL_CAPACITY: usize = 256;

struct ActiveRequest {
    cancel_tx: watch::Sender<bool>,
    ack_permits: Arc<Semaphore>,
    abort: AbortHandle,
    exited: Arc<AtomicBool>,
}

/// Drives one authenticated Effect-RPC JSON WebSocket connection until close or `Eof`.
pub(crate) async fn run_connection(
    socket: WebSocket,
    state: ServerState,
    session: AuthenticatedSession,
    capabilities: ClientCapabilities,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = mpsc::channel::<FromServerEncoded>(OUTBOUND_CHANNEL_CAPACITY);

    tracing::debug!(
        session_id = %public_session_id(&session.session_id),
        subject = %session.subject,
        capabilities = ?capabilities.advertised(),
        "accepted /ws Effect-RPC connection"
    );

    let writer_task = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            match encode_server_frame(&frame) {
                Ok(encoded) => {
                    if ws_tx.send(Message::Text(encoded.into())).await.is_err() {
                        break;
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "refused to send invalid Effect-RPC server frame");
                }
            }
        }
        let _ = ws_tx.close().await;
    });

    let active: Arc<Mutex<HashMap<RequestId, ActiveRequest>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let session = Arc::new(session);

    while let Some(next_message) = ws_rx.next().await {
        let message = match next_message {
            Ok(msg) => msg,
            Err(error) => {
                tracing::debug!(%error, "WebSocket receive error; closing session");
                break;
            }
        };

        match message {
            Message::Text(text) => {
                let frames = match decode_client_frame(text.as_str()) {
                    Ok(frames) => frames,
                    Err(error) => {
                        let _ = out_tx
                            .send(FromServerEncoded::Defect {
                                defect: json!({
                                    "_tag": "RpcProtocolError",
                                    "code": "invalid_frame",
                                    "message": error.to_string(),
                                }),
                            })
                            .await;
                        continue;
                    }
                };

                let mut eof_received = false;
                for frame in frames {
                    match frame {
                        FromClientEncoded::Ping => {
                            if out_tx.send(FromServerEncoded::Pong).await.is_err() {
                                eof_received = true;
                                break;
                            }
                        }
                        FromClientEncoded::Eof => {
                            eof_received = true;
                            break;
                        }
                        FromClientEncoded::Ack { request_id } => {
                            let active_guard = active.lock();
                            if let Some(entry) = active_guard.get(&request_id)
                                && entry.ack_permits.available_permits() < STREAM_ACK_WINDOW
                            {
                                entry.ack_permits.add_permits(1);
                            }
                        }
                        FromClientEncoded::Interrupt { request_id } => {
                            let removed = active.lock().remove(&request_id);
                            if let Some(entry) = removed {
                                let _ = entry.cancel_tx.send(true);
                                entry.abort.abort();
                                if !entry.exited.swap(true, Ordering::AcqRel) {
                                    let _ = out_tx
                                        .send(FromServerEncoded::Exit {
                                            request_id,
                                            exit: interrupt_exit(),
                                        })
                                        .await;
                                }
                            }
                        }
                        FromClientEncoded::Request {
                            id,
                            tag,
                            payload,
                            is_notification,
                            discard,
                            ..
                        } => {
                            let suppress_exit =
                                is_notification == Some(true) || discard == Some(true);
                            handle_request(
                                &state,
                                &session,
                                &active,
                                &out_tx,
                                id,
                                tag,
                                payload,
                                suppress_exit,
                            )
                            .await;
                        }
                    }
                }

                if eof_received {
                    break;
                }
            }
            Message::Close(_) => break,
            Message::Binary(_) => {
                let _ = out_tx
                    .send(FromServerEncoded::Defect {
                        defect: json!({
                            "_tag": "RpcProtocolError",
                            "code": "unsupported_binary_frame",
                            "message": "Effect-RPC JSON transport accepts UTF-8 text frames only",
                        }),
                    })
                    .await;
            }
            Message::Ping(_) | Message::Pong(_) => {}
        }
    }

    cancel_all_active(&active);
    drop(out_tx);
    let _ = writer_task.await;
}

#[allow(clippy::too_many_arguments)]
async fn handle_request(
    state: &ServerState,
    session: &Arc<AuthenticatedSession>,
    active: &Arc<Mutex<HashMap<RequestId, ActiveRequest>>>,
    out_tx: &mpsc::Sender<FromServerEncoded>,
    request_id: RequestId,
    tag: String,
    payload: Value,
    suppress_exit: bool,
) {
    let Some(method) = WsRpcMethod::from_tag(&tag) else {
        if !suppress_exit {
            let _ = out_tx
                .send(FromServerEncoded::Exit {
                    request_id,
                    exit: unknown_method_exit(&tag),
                })
                .await;
        }
        return;
    };

    if let Err(auth_err) = authorize_ws_request(state, session, method, &payload) {
        if !suppress_exit {
            let _ = out_tx
                .send(FromServerEncoded::Exit {
                    request_id,
                    exit: error_to_exit(&auth_err),
                })
                .await;
        }
        return;
    }

    let (cancel_tx, cancel_rx) = watch::channel(false);
    let ack_permits = Arc::new(Semaphore::new(STREAM_ACK_WINDOW));
    let exited = Arc::new(AtomicBool::new(false));

    let state_clone = state.clone();
    let session_clone = Arc::clone(session);
    let active_clone = Arc::clone(active);
    let out_tx_clone = out_tx.clone();
    let id_clone = request_id.clone();
    let exited_clone = Arc::clone(&exited);
    let permits_clone = Arc::clone(&ack_permits);

    // Hold the registry lock across spawn + insert so fast completions cannot remove before insert.
    let mut active_guard = active.lock();
    if let Some(previous) = active_guard.remove(&request_id) {
        let _ = previous.cancel_tx.send(true);
        previous.abort.abort();
    }

    let join_handle = if method.is_stream() {
        tokio::spawn(async move {
            let emitter = StreamEmitter::new(
                id_clone.clone(),
                out_tx_clone.clone(),
                permits_clone,
                cancel_rx,
            );
            let outcome = run_stream(state_clone, method, payload, emitter).await;
            active_clone.lock().remove(&id_clone);
            if !suppress_exit && !exited_clone.swap(true, Ordering::AcqRel) {
                let exit = match outcome {
                    Ok(()) => ExitEncoded::Success { value: Value::Null },
                    Err(ref error) => error_to_exit(error),
                };
                let _ = out_tx_clone
                    .send(FromServerEncoded::Exit {
                        request_id: id_clone,
                        exit,
                    })
                    .await;
            }
        })
    } else {
        tokio::spawn(async move {
            let outcome = dispatch_unary(&state_clone, &session_clone, method, payload).await;
            active_clone.lock().remove(&id_clone);
            if !suppress_exit && !exited_clone.swap(true, Ordering::AcqRel) {
                let exit = match outcome {
                    Ok(value) => ExitEncoded::Success { value },
                    Err(ref error) => error_to_exit(error),
                };
                let _ = out_tx_clone
                    .send(FromServerEncoded::Exit {
                        request_id: id_clone,
                        exit,
                    })
                    .await;
            }
        })
    };

    active_guard.insert(
        request_id,
        ActiveRequest {
            cancel_tx,
            ack_permits,
            abort: join_handle.abort_handle(),
            exited,
        },
    );
}

fn cancel_all_active(active: &Mutex<HashMap<RequestId, ActiveRequest>>) {
    let entries: Vec<ActiveRequest> = active.lock().drain().map(|(_, entry)| entry).collect();
    for entry in entries {
        let _ = entry.cancel_tx.send(true);
        entry.abort.abort();
    }
}
