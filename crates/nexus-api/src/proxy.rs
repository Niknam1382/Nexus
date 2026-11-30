//! OpenAI-compatible proxy with Session Guard.
//!
//! Responsibilities, in order:
//! 1. authenticate (middleware) and parse enough of the body to know the session;
//! 2. persist the full message array *before* forwarding (so a crash still leaves a
//!    coherent transcript behind);
//! 3. stream the engine's SSE straight through, while accumulating the assistant
//!    text for the session store;
//! 4. tell the client what happened via `X-Nexus-*` headers, including
//!    `X-Nexus-Restart` when the engine was restarted since the last request.

use std::sync::atomic::Ordering;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::Value;

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub async fn chat_completions(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match forward(state, headers, body).await {
        Ok(response) => response,
        Err(e) => e.into_response(),
    }
}

async fn forward(state: AppState, headers: HeaderMap, body: Bytes) -> ApiResult<Response> {
    let payload: Value = serde_json::from_slice(&body)
        .map_err(|e| ApiError::BadRequest(format!("invalid JSON body: {e}")))?;
    let messages = payload
        .get("messages")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    if messages.is_empty() {
        return Err(ApiError::BadRequest(
            "messages must be a non-empty array".into(),
        ));
    }
    let stream = payload
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let model = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("nexus")
        .to_string();
    let session_id = headers
        .get("x-nexus-session")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            payload
                .get("user")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "default".to_string());

    let status = state.supervisor.status().await;
    if !status.is_ready() {
        let detail = status
            .last_error
            .clone()
            .unwrap_or_else(|| "loading".into());
        return Err(ApiError::EngineUnavailable(format!(
            "engine is {:?}: {detail}. Nexus restarts it automatically; retry in a moment.",
            status.state
        )));
    }

    // Session Guard: the write happens before the request leaves this process.
    let turn_id = state
        .sessions
        .begin(&session_id, &model, &messages)
        .map_err(ApiError::from)?;

    let generation = status.generation;
    let previous = state.last_generation.swap(generation, Ordering::SeqCst);
    let restarted = previous != 0 && previous != generation;

    let mut request = state
        .http
        .post(format!(
            "http://127.0.0.1:{}/v1/chat/completions",
            state.engine_port
        ))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.clone());
    if let Some(accept) = headers.get(header::ACCEPT) {
        request = request.header(header::ACCEPT, accept.clone());
    }

    let upstream = match request.send().await {
        Ok(resp) => resp,
        Err(e) => {
            let _ = state.sessions.complete(turn_id, None, "upstream_error");
            return Err(ApiError::Upstream(format!(
                "engine request failed: {e}. The supervisor will restart it; retry in a moment."
            )));
        }
    };

    let upstream_status = upstream.status();
    if !upstream_status.is_success() {
        let text = upstream.text().await.unwrap_or_default();
        let _ = state.sessions.complete(turn_id, None, "upstream_error");
        return Ok(build_response(
            StatusCode::from_u16(upstream_status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
            "application/json",
            Body::from(text),
            &state,
            &status,
            restarted,
        ));
    }

    let response = if stream {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(64);
        let sessions = state.sessions.clone();
        let generation_now = generation;
        tokio::spawn(async move {
            let mut carry = String::new();
            let mut assistant = String::new();
            let mut interrupted = false;
            let mut upstream = Box::pin(upstream.bytes_stream());
            while let Some(chunk) = upstream.next().await {
                match chunk {
                    Ok(bytes) => {
                        accumulate_sse(
                            &mut carry,
                            &String::from_utf8_lossy(&bytes),
                            &mut assistant,
                        );
                        if tx.send(Ok(bytes)).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        interrupted = true;
                        tracing::warn!(error = %e, "upstream stream broke");
                        let notice = format!(
                            "data: {{\"nexus\":{{\"error\":\"engine_restarting\",\"detail\":{}}},\"choices\":[{{\"delta\":{{}},\"index\":0,\"finish_reason\":null}}]}}\n\n",
                            serde_json::to_string(&e.to_string()).unwrap_or_else(|_| "\"error\"".into())
                        );
                        let _ = tx.send(Ok(Bytes::from(notice))).await;
                        break;
                    }
                }
            }
            let status_text = if interrupted { "interrupted" } else { "ok" };
            let _ = sessions.complete(
                turn_id,
                if assistant.is_empty() {
                    None
                } else {
                    Some(&assistant)
                },
                status_text,
            );
            tracing::debug!(generation = generation_now, "stream finished");
        });

        let body_stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        build_response(
            StatusCode::OK,
            "text/event-stream",
            Body::from_stream(body_stream),
            &state,
            &status,
            restarted,
        )
    } else {
        let bytes = upstream
            .bytes()
            .await
            .map_err(|e| ApiError::Upstream(format!("failed to read engine response: {e}")))?;
        let text = extract_message(&bytes);
        let _ = state.sessions.complete(turn_id, text.as_deref(), "ok");
        build_response(
            StatusCode::OK,
            "application/json",
            Body::from(bytes),
            &state,
            &status,
            restarted,
        )
    };

    Ok(response)
}

fn build_response(
    status: StatusCode,
    content_type: &str,
    body: Body,
    state: &AppState,
    engine: &nexus_engine::EngineStatus,
    restarted: bool,
) -> Response {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store");
    let headers = builder
        .headers_mut()
        .expect("builder has valid headers so far");
    if let Some(model) = &engine.model_id {
        if let Ok(v) = HeaderValue::from_str(model) {
            headers.insert("x-nexus-model", v);
        }
    }
    if let Some(ctx) = engine.ctx {
        if let Ok(v) = HeaderValue::from_str(&ctx.to_string()) {
            headers.insert("x-nexus-context", v);
        }
    }
    if let Some(kv) = &engine.kv {
        if let Ok(v) = HeaderValue::from_str(kv) {
            headers.insert("x-nexus-kv", v);
        }
    }
    if let Ok(v) = HeaderValue::from_str(&engine.generation.to_string()) {
        headers.insert("x-nexus-engine-generation", v);
    }
    if let Ok(v) = HeaderValue::from_str(&state.engine_port.to_string()) {
        headers.insert("x-nexus-engine-port", v);
    }
    if restarted {
        headers.insert("x-nexus-restart", HeaderValue::from_static("true"));
    }
    builder.body(body).unwrap_or_else(|_| {
        (StatusCode::INTERNAL_SERVER_ERROR, "response build failed").into_response()
    })
}

/// Accumulate assistant text out of an SSE stream. `carry` holds a partial line
/// between chunks, because a `data:` event can split anywhere.
pub fn accumulate_sse(carry: &mut String, chunk: &str, assistant: &mut String) {
    carry.push_str(chunk);
    while let Some(idx) = carry.find('\n') {
        let line: String = carry.drain(..=idx).collect();
        let line = line.trim_end();
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if let Some(text) = value["choices"][0]["delta"]["content"].as_str() {
            assistant.push_str(text);
        } else if let Some(text) = value["choices"][0]["message"]["content"].as_str() {
            assistant.push_str(text);
        }
    }
}

pub fn extract_message(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    value["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulates_fragmented_sse_events() {
        let mut carry = String::new();
        let mut text = String::new();
        accumulate_sse(
            &mut carry,
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"cont",
            &mut text,
        );
        assert_eq!(text, "Hel");
        accumulate_sse(
            &mut carry,
            "ent\":\"lo\"}}]}\n\ndata: [DONE]\n\n",
            &mut text,
        );
        assert_eq!(text, "Hello", "split events must be reassembled");
    }

    #[test]
    fn ignores_comments_and_junk() {
        let mut carry = String::new();
        let mut text = String::new();
        accumulate_sse(&mut carry, ": keep-alive\n\nnot json\n", &mut text);
        assert!(text.is_empty());
    }

    #[test]
    fn extracts_content_from_a_completion() {
        let body = br#"{"choices":[{"message":{"role":"assistant","content":"done"}}]}"#;
        assert_eq!(extract_message(body).as_deref(), Some("done"));
        assert!(extract_message(b"not json").is_none());
    }
}
