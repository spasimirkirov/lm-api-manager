//! The local gateway (--serve): an OpenAI-compatible HTTP server on 127.0.0.1.
//!
//! Security model:
//! - binds to 127.0.0.1 on a port the OS picks;
//! - every request needs "Authorization: Bearer <session token>" (PAL_ENGINE_SESSION_TOKEN, new
//!   on every start), compared in constant time;
//! - any request with an Origin header is refused and no CORS headers are sent, so a web page
//!   open in a browser cannot use the gateway;
//! - a key is added only to the upstream request of the provider the model prefix names, and
//!   never over plain http to another computer unless the user allowed exactly that;
//! - Pal Engine's X-Pal-Purpose (what a chat request is for: chat, summary, vision…) goes on only
//!   to the user's own servers (LM Studio, Ollama, custom), never to a cloud account;
//! - a recording to transcribe (Hearing, stt) goes only to the provider its model names, like a chat.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use subtle::ConstantTimeEq;

use crate::config::{migrate_legacy_ticks, Provider, ProviderStore};
use crate::upstream::{
    auth_headers, connection_error, map_status, provider_models, read_limited, send_retry, upstream_url, GivenModel,
    UpstreamError, MAX_ERROR_BODY, TOTAL_TIMEOUT,
};
use crate::{elevenlabs, info, warn};

pub const PROTOCOL: u32 = 1;
const MAX_REQUEST_BYTES: usize = 20 * 1024 * 1024; // chat requests can carry base64 images
/// The upstream model list is asked again after this; ticks, address or key changes reset it at once.
const MODELS_CACHE: Duration = Duration::from_secs(60);
const IMAGES_TIMEOUT: Duration = Duration::from_secs(120);
const SPEECH_TIMEOUT: Duration = Duration::from_secs(120);
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(90);
/// The longest recording to transcribe (OpenAI's own limit is 25 MB).
const MAX_TRANSCRIBE_BYTES: usize = 25 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 40 * 1024 * 1024;
const MAX_AUDIO_BYTES: usize = 64 * 1024 * 1024;
/// Upstream response headers worth passing on; the rest (cookies, server ids) stay behind.
/// What a request from Pal Engine is for. Passed on to the user's own servers only.
pub const PURPOSE_HEADER: &str = "x-pal-purpose";

/// The X-Pal-Purpose value to pass on to `provider`, or None: never to a cloud account, and only
/// a short lowercase word (letters, digits, _ and -), so nothing else can ride along.
pub fn purpose_for(provider: &Provider, incoming: &HeaderMap) -> Option<HeaderValue> {
    if provider.preset().map(|p| p.category == "cloud").unwrap_or(false) {
        return None;
    }
    let value = incoming.get(PURPOSE_HEADER)?.to_str().ok()?.trim();
    let ok = !value.is_empty()
        && value.len() <= 32
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if ok { HeaderValue::from_str(value).ok() } else { None }
}

const PASS_HEADERS: [&str; 4] = ["content-type", "cache-control", "x-request-id", "openai-processing-ms"];

pub struct AppState {
    pub store: ProviderStore,
    pub token: String,
    pub client: reqwest::Client,
    pub download: reqwest::Client,
    cache: Mutex<HashMap<String, (String, Instant, Vec<GivenModel>)>>,
}

impl AppState {
    pub fn new(store: ProviderStore, token: String) -> Result<Arc<Self>, String> {
        if token.chars().count() < 32 {
            return Err("The session token must be at least 32 characters".into());
        }
        Ok(Arc::new(AppState {
            store,
            token,
            client: crate::upstream::api_client(),
            download: crate::upstream::download_client(),
            cache: Mutex::new(HashMap::new()),
        }))
    }
}

type Shared = Arc<AppState>;

fn error_response(status: u16, message: impl Into<String>, code: &str, err_type: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    (status, Json(json!({"error": {"message": message.into(), "type": err_type, "code": code}}))).into_response()
}

fn upstream_error_response(error: &UpstreamError) -> Response {
    let status = StatusCode::from_u16(error.status).unwrap_or(StatusCode::BAD_GATEWAY);
    (status, Json(error.body())).into_response()
}

fn gateway_error(provider: &Provider, error: UpstreamError, what: &str) -> Response {
    warn!("{what} via {} failed: {}", provider.id, error.code);
    upstream_error_response(&error)
}

/// "deepseek/deepseek-chat" -> ("deepseek", "deepseek-chat"). Only the first slash splits:
/// OpenRouter models have their own ("openrouter/openai/gpt-4o").
pub fn split_model(model: &str) -> Option<(&str, &str)> {
    let (provider, model) = model.split_once('/')?;
    (!provider.is_empty() && !model.is_empty()).then_some((provider, model))
}

async fn guard(State(state): State<Shared>, request: Request, next: Next) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return error_response(403, "Browser requests are not allowed.", "origin_forbidden", "permission_error");
    }
    let expected = format!("Bearer {}", state.token);
    let given = request.headers().get(header::AUTHORIZATION).map(|v| v.as_bytes()).unwrap_or(b"");
    if !bool::from(given.ct_eq(expected.as_bytes())) {
        return error_response(401, "Missing or wrong session token.", "unauthorized", "authentication_error");
    }
    next.run(request).await
}

fn parse_object(raw: &[u8]) -> Result<Map<String, Value>, Response> {
    match serde_json::from_slice::<Value>(raw) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(error_response(400, "The request body must be a JSON object.", "invalid_json", "invalid_request_error")),
        Err(_) => Err(error_response(400, "The request body is not valid JSON.", "invalid_json", "invalid_request_error")),
    }
}

/// An error unless this model is registered for `service`. Nothing registered means no
/// models, except a provider saved before 0.3.1 that is not migrated yet.
fn check_model(provider: &Provider, model: &str, service: &str) -> Result<(), Response> {
    match provider.model_services(model) {
        None if provider.models.is_empty() && service == "chat" && provider.legacy_all_chat => Ok(()),
        None => Err(error_response(
            404,
            format!("{} has no model \"{model}\" in its list.", provider.name),
            "model_not_found",
            "invalid_request_error",
        )),
        Some(services) if !services.iter().any(|s| s == service) => Err(error_response(
            404,
            format!("\"{model}\" is not set up for {service} in {}.", provider.name),
            "model_not_found",
            "invalid_request_error",
        )),
        Some(_) => Ok(()),
    }
}

/// (provider, upstream model, key) for a "<provider>/<model>" id.
fn resolve(state: &AppState, model: Option<&str>, service: &str) -> Result<(Provider, String, String), Response> {
    let Some((provider_id, upstream_model)) = split_model(model.unwrap_or("")) else {
        return Err(error_response(400, "The model must look like \"<provider>/<model>\".", "invalid_model", "invalid_request_error"));
    };
    let Some(provider) = state.store.get(provider_id) else {
        return Err(error_response(404, format!("No provider \"{provider_id}\" is set up."), "provider_not_found", "invalid_request_error"));
    };
    check_model(&provider, upstream_model, service)?;
    let key = state.store.key(&provider.id);
    if key.is_empty() && !provider.key_optional() {
        return Err(upstream_error_response(&UpstreamError::missing_key(&provider)));
    }
    if !key.is_empty() && provider.is_http_remote() && !provider.allow_key_over_http {
        return Err(error_response(
            403,
            format!("{} uses plain http to another computer, so its key is not sent. Use https, or allow it in LM API Manager.", provider.name),
            "insecure_key",
            "permission_error",
        ));
    }
    Ok((provider, upstream_model.to_string(), key))
}

async fn health(State(state): State<Shared>) -> Response {
    Json(json!({"status": "ok", "version": env!("CARGO_PKG_VERSION"), "providers": state.store.providers().len()})).into_response()
}

async fn models(State(state): State<Shared>) -> Response {
    let providers = state.store.providers();
    let jobs = providers.iter().map(|provider| {
        let state = state.clone();
        async move {
            let key = state.store.key(&provider.id);
            let signature = format!("{}|{}|{}", provider.base_url, serde_json::to_string(&provider.models).unwrap_or_default(), !key.is_empty());
            if let Some((saved, at, entries)) = state.cache.lock().unwrap().get(&provider.id) {
                if saved == &signature && at.elapsed() < MODELS_CACHE {
                    return (provider, Ok(entries.clone()));
                }
            }
            let result = provider_models(&state.client, provider, &key).await;
            if let Ok(entries) = &result {
                if provider.legacy_all_chat && !entries.is_empty() {
                    let ids: Vec<String> = entries.iter().map(|e| e.id.clone()).collect();
                    if !migrate_legacy_ticks(state.store.path(), &provider.id, &ids) {
                        warn!("Could not save the migrated models of {}", provider.id);
                    }
                }
                state.cache.lock().unwrap().insert(provider.id.clone(), (signature, Instant::now(), entries.clone()));
            }
            (provider, result)
        }
    });
    let mut data = Vec::new();
    let mut errors = Vec::new();
    for (provider, result) in futures_util::future::join_all(jobs).await {
        match result {
            Ok(entries) => data.extend(entries.into_iter().map(|entry| {
                json!({"id": format!("{}/{}", provider.id, entry.id), "object": "model", "owned_by": provider.name,
                       "provider_id": provider.id, "provider_name": provider.name, "free": entry.free,
                       "services": entry.services})
            })),
            Err(error) => {
                warn!("Model list of {} failed: {}", provider.id, error.code);
                errors.push(json!({"provider": provider.id, "message": error.message, "code": error.code}));
            }
        }
    }
    // "errors" is an extension: Pal Engine shows which provider failed instead of an empty list.
    Json(json!({"object": "list", "data": data, "errors": errors})).into_response()
}

/// Logs when a streamed answer ends (the stream is dropped), however it ends.
struct DoneLog {
    provider: String,
    started: Instant,
}

impl Drop for DoneLog {
    fn drop(&mut self) {
        info!("Chat via {} done in {:.1} s", self.provider, self.started.elapsed().as_secs_f64());
    }
}

async fn chat_completions(State(state): State<Shared>, incoming: HeaderMap, raw: Bytes) -> Response {
    let mut body = match parse_object(&raw) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let (provider, upstream_model, key) = match resolve(&state, body.get("model").and_then(Value::as_str), "chat") {
        Ok(found) => found,
        Err(response) => return response,
    };
    body.insert("model".into(), json!(upstream_model));
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let mut request = state
        .client
        .post(upstream_url(&provider, "chat/completions"))
        .headers(auth_headers(&provider, &key))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, if stream { "text/event-stream" } else { "application/json" })
        .body(serde_json::to_vec(&body).unwrap_or_default());
    if let Some(purpose) = purpose_for(&provider, &incoming) {
        request = request.header(HeaderName::from_static(PURPOSE_HEADER), purpose);
    }
    if !stream {
        request = request.timeout(TOTAL_TIMEOUT);
    }
    let started = Instant::now();
    let upstream = match send_retry(request).await {
        Ok(upstream) => upstream,
        Err(error) => return gateway_error(&provider, connection_error(&provider, &error), "Chat"),
    };
    let status = upstream.status().as_u16();
    if status != 200 {
        let raw = read_limited(upstream, MAX_ERROR_BODY).await.unwrap_or_default();
        let error = map_status(&provider, status, &raw, &state.store.all_keys());
        warn!("Chat via {} failed: HTTP {status} ({})", provider.id, error.code);
        return upstream_error_response(&error);
    }
    let mut response = Response::builder().status(200);
    let headers = response.headers_mut().expect("builder");
    for name in PASS_HEADERS {
        if let Some(value) = upstream.headers().get(name) {
            headers.insert(name, value.clone());
        }
    }
    if stream {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    // Chunk by chunk, as they arrive: no buffering of the stream.
    let done = DoneLog { provider: provider.id.clone(), started };
    let chunks = upstream.bytes_stream().map(move |chunk| {
        let _ = &done;
        chunk
    });
    response.body(Body::from_stream(chunks)).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn parse_size(size: &str) -> (u32, u32) {
    size.to_lowercase()
        .split_once('x')
        .and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)))
        .unwrap_or((1024, 1024))
}

/// A provider that answers with a picture address: fetch it (https only, no key) as base64.
async fn download_image(state: &AppState, provider: &Provider, url: &str) -> Result<String, UpstreamError> {
    if !url.starts_with("https://") {
        return Err(UpstreamError::new(502, format!("{} sent an image address that is not https.", provider.name), "upstream_bad_response", "api_error"));
    }
    let response = state.download.get(url).send().await.map_err(|e| connection_error(provider, &e))?;
    if response.status() != 200 {
        return Err(UpstreamError::new(502, format!("Could not download the image from {}.", provider.name), "upstream_bad_response", "api_error"));
    }
    let raw = read_limited(response, MAX_IMAGE_BYTES).await.map_err(|e| connection_error(provider, &e))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(raw))
}

async fn images_generations(State(state): State<Shared>, raw: Bytes) -> Response {
    let body = match parse_object(&raw) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let (provider, upstream_model, key) = match resolve(&state, body.get("model").and_then(Value::as_str), "images") {
        Ok(found) => found,
        Err(response) => return response,
    };
    let Some(prompt) = body.get("prompt").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) else {
        return error_response(400, "The prompt is missing.", "invalid_prompt", "invalid_request_error");
    };
    if !provider.adapter().is_empty() {
        return error_response(400, format!("{} does not make pictures.", provider.name), "unsupported_service", "invalid_request_error");
    }
    let n = body.get("n").and_then(Value::as_u64).filter(|n| (1..=4).contains(n)).unwrap_or(1);
    let size = body.get("size").and_then(Value::as_str).unwrap_or("1024x1024");
    let mut upstream = json!({"model": upstream_model, "prompt": prompt, "n": n});
    if provider.preset().map(|p| p.images_style) == Some("together") {
        let (width, height) = parse_size(size);
        upstream["width"] = json!(width);
        upstream["height"] = json!(height);
        upstream["response_format"] = json!("base64");
    } else {
        upstream["size"] = json!(size);
        // gpt-image models always answer b64_json and refuse the parameter.
        if !upstream_model.to_lowercase().starts_with("gpt-image") {
            upstream["response_format"] = json!("b64_json");
        }
    }
    let started = Instant::now();
    let result: Result<Vec<Value>, UpstreamError> = async {
        let response = send_retry(
            state
                .client
                .post(upstream_url(&provider, "images/generations"))
                .headers(auth_headers(&provider, &key))
                .json(&upstream)
                .timeout(IMAGES_TIMEOUT),
        )
        .await
            .map_err(|e| connection_error(&provider, &e))?;
        let status = response.status().as_u16();
        let raw = read_limited(response, MAX_IMAGE_BYTES * 2).await.map_err(|e| connection_error(&provider, &e))?;
        if status != 200 {
            return Err(map_status(&provider, status, &raw[..raw.len().min(MAX_ERROR_BODY)], &state.store.all_keys()));
        }
        let data: Value = serde_json::from_slice(&raw).map_err(|_| {
            UpstreamError::new(502, format!("{} sent an answer that is not JSON.", provider.name), "upstream_bad_response", "api_error")
        })?;
        let mut pictures = Vec::new();
        for item in data.get("data").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
            if let Some(b64) = item.get("b64_json").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                pictures.push(json!({"b64_json": b64}));
            } else if let Some(url) = item.get("url").and_then(Value::as_str) {
                pictures.push(json!({"b64_json": download_image(&state, &provider, url).await?}));
            }
        }
        if pictures.is_empty() {
            return Err(UpstreamError::new(502, format!("{} sent no picture.", provider.name), "upstream_bad_response", "api_error"));
        }
        Ok(pictures)
    }
    .await;
    match result {
        Ok(pictures) => {
            info!("Image via {} done in {:.1} s", provider.id, started.elapsed().as_secs_f64());
            let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            Json(json!({"created": created, "data": pictures})).into_response()
        }
        Err(error) => gateway_error(&provider, error, "Image"),
    }
}

/// Some providers wrap the audio in JSON as base64: take it, or fail clearly.
fn audio_from_json(provider: &Provider, raw: &[u8]) -> Result<Bytes, UpstreamError> {
    let fail = || UpstreamError::new(502, format!("{} did not send audio.", provider.name), "upstream_bad_response", "api_error");
    let data: Value = serde_json::from_slice(raw).map_err(|_| fail())?;
    let value = data.get("audio").or_else(|| data.get("b64_json")).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(fail)?;
    let encoded = value.split_once(',').map(|(_, b)| b).unwrap_or(value);
    base64::engine::general_purpose::STANDARD.decode(encoded).map(Bytes::from).map_err(|_| fail())
}

async fn audio_speech(State(state): State<Shared>, raw: Bytes) -> Response {
    let body = match parse_object(&raw) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let (provider, upstream_model, key) = match resolve(&state, body.get("model").and_then(Value::as_str), "tts") {
        Ok(found) => found,
        Err(response) => return response,
    };
    let Some(text) = body.get("input").and_then(Value::as_str).filter(|t| !t.trim().is_empty()) else {
        return error_response(400, "The input text is missing.", "invalid_input", "invalid_request_error");
    };
    let voice = body.get("voice").and_then(Value::as_str).unwrap_or("");
    let format = match body.get("response_format").and_then(Value::as_str) {
        Some("wav") => "wav",
        _ => "mp3",
    };
    let speed = body.get("speed").and_then(Value::as_f64);
    let started = Instant::now();
    let result: Result<(Bytes, &'static str), UpstreamError> = if provider.adapter() == "elevenlabs" {
        if voice.is_empty() {
            return error_response(400, "ElevenLabs needs a voice id.", "invalid_voice", "invalid_request_error");
        }
        elevenlabs::speech(&state.client, &provider, &key, &upstream_model, text, voice, format, speed).await
    } else {
        async {
            let mut upstream = json!({"model": upstream_model, "input": text, "response_format": format});
            if !voice.is_empty() {
                upstream["voice"] = json!(voice);
            }
            if let Some(speed) = speed {
                upstream["speed"] = json!(speed);
            }
            let response = send_retry(
                state
                    .client
                    .post(upstream_url(&provider, "audio/speech"))
                    .headers(auth_headers(&provider, &key))
                    .json(&upstream)
                    .timeout(SPEECH_TIMEOUT),
            )
            .await
                .map_err(|e| connection_error(&provider, &e))?;
            let status = response.status().as_u16();
            let is_json = response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.to_ascii_lowercase().contains("json"));
            let raw = read_limited(response, MAX_AUDIO_BYTES).await.map_err(|e| connection_error(&provider, &e))?;
            if status != 200 {
                return Err(map_status(&provider, status, &raw[..raw.len().min(MAX_ERROR_BODY)], &state.store.all_keys()));
            }
            let audio = if is_json { audio_from_json(&provider, &raw)? } else { raw };
            if audio.is_empty() {
                return Err(UpstreamError::new(502, format!("{} did not send audio.", provider.name), "upstream_bad_response", "api_error"));
            }
            Ok((audio, if format == "wav" { "audio/wav" } else { "audio/mpeg" }))
        }
        .await
    };
    match result {
        Ok((audio, content_type)) => {
            info!("Speech via {} done in {:.1} s", provider.id, started.elapsed().as_secs_f64());
            ([(header::CONTENT_TYPE, content_type)], audio).into_response()
        }
        Err(error) => gateway_error(&provider, error, "Speech"),
    }
}

/// What a transcription request sends upstream: the language and prompt only when set, short.
pub fn transcription_fields(query: &HashMap<String, String>) -> Vec<(&'static str, String)> {
    let mut fields = Vec::new();
    if let Some(language) = query.get("language").map(|l| l.trim().to_ascii_lowercase()) {
        if !language.is_empty() && language.len() <= 8 && language.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
            fields.push(("language", language));
        }
    }
    if let Some(prompt) = query.get("prompt").map(|p| p.trim()) {
        if !prompt.is_empty() {
            fields.push(("prompt", prompt.chars().take(1000).collect()));
        }
    }
    fields
}

/// The text of a transcription reply ({"text": ...}, or plain text from a server that ignores
/// response_format).
pub fn transcription_text(raw: &[u8]) -> Option<String> {
    let text = match serde_json::from_slice::<Value>(raw) {
        Ok(data) => data.get("text").and_then(Value::as_str)?.to_string(),
        Err(_) => String::from_utf8(raw.to_vec()).ok()?,
    };
    Some(text.trim().to_string())
}

/// POST /v1/audio/transcriptions?model=<provider>/<model>&language=hu&prompt=...
/// The body is the recording itself (audio/wav from Pal Engine); it goes on to the provider as the
/// usual OpenAI multipart request (file, model, response_format=json). Speech recognition on a
/// server of the user's own (speaches, faster-whisper-server, LocalAI, a GPU box) or an online
/// account, for a model ticked for Hearing (stt).
async fn audio_transcriptions(
    State(state): State<Shared>,
    Query(query): Query<HashMap<String, String>>,
    incoming: HeaderMap,
    raw: Bytes,
) -> Response {
    let (provider, upstream_model, key) = match resolve(&state, query.get("model").map(String::as_str), "stt") {
        Ok(found) => found,
        Err(response) => return response,
    };
    if raw.is_empty() {
        return error_response(400, "The recording is missing.", "invalid_input", "invalid_request_error");
    }
    let content_type = incoming
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.starts_with("audio/"))
        .unwrap_or("audio/wav")
        .to_string();
    let file_name = if content_type.contains("mpeg") { "speech.mp3" } else { "speech.wav" };
    let started = Instant::now();
    let result: Result<String, UpstreamError> = async {
        let part = reqwest::multipart::Part::bytes(raw.to_vec())
            .file_name(file_name)
            .mime_str(&content_type)
            .map_err(|_| UpstreamError::new(400, "The recording type is not supported.".to_string(), "invalid_input", "invalid_request_error"))?;
        let mut form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("model", upstream_model.clone())
            .text("response_format", "json");
        for (name, value) in transcription_fields(&query) {
            form = form.text(name, value);
        }
        let mut request = state
            .client
            .post(upstream_url(&provider, "audio/transcriptions"))
            .headers(auth_headers(&provider, &key))
            .multipart(form)
            .timeout(TRANSCRIBE_TIMEOUT);
        if let Some(purpose) = purpose_for(&provider, &incoming) {
            request = request.header(HeaderName::from_static(PURPOSE_HEADER), purpose);
        }
        let response = request.send().await.map_err(|e| connection_error(&provider, &e))?;
        let status = response.status().as_u16();
        let body = read_limited(response, MAX_ERROR_BODY * 64).await.map_err(|e| connection_error(&provider, &e))?;
        if status != 200 {
            return Err(map_status(&provider, status, &body[..body.len().min(MAX_ERROR_BODY)], &state.store.all_keys()));
        }
        transcription_text(&body)
            .ok_or_else(|| UpstreamError::new(502, format!("{} did not send text.", provider.name), "upstream_bad_response", "api_error"))
    }
    .await;
    match result {
        Ok(text) => {
            info!("Transcription via {} done in {:.1} s", provider.id, started.elapsed().as_secs_f64());
            Json(json!({"text": text})).into_response()
        }
        Err(error) => gateway_error(&provider, error, "Transcription"),
    }
}

async fn audio_voices(State(state): State<Shared>, Query(query): Query<HashMap<String, String>>) -> Response {
    let (provider, _model, key) = match resolve(&state, query.get("model").map(String::as_str), "tts") {
        Ok(found) => found,
        Err(response) => return response,
    };
    let voices = if provider.adapter() == "elevenlabs" {
        match elevenlabs::list_voices(&state.client, &provider, &key).await {
            Ok(voices) => voices,
            Err(error) => return gateway_error(&provider, error, "Voices"),
        }
    } else {
        let fixed = provider.preset().map(|p| p.voices).unwrap_or(&[]);
        if fixed.is_empty() && provider.preset().is_none_or(|p| p.category != "cloud") {
            // A server of your own (a TTS server, LM Studio on the laptop) may list its voices.
            server_voices(&state, &provider, &key, query.get("model").map(String::as_str).unwrap_or("")).await
        } else {
            fixed.iter().map(|name| json!({"id": name, "name": name})).collect()
        }
    };
    Json(json!({"data": voices})).into_response()
}

/// GET <base>/audio/voices of an own server, in any of the usual shapes; nothing on failure
/// (many servers have no such list and take any voice name).
async fn server_voices(state: &AppState, provider: &Provider, key: &str, model: &str) -> Vec<Value> {
    let upstream_model = split_model(model).map(|(_, m)| m).unwrap_or("");
    let Ok(response) = state
        .client
        .get(upstream_url(provider, "audio/voices"))
        .query(&[("model", upstream_model)])
        .headers(auth_headers(provider, key))
        .timeout(Duration::from_secs(15))
        .send()
        .await
    else {
        return Vec::new();
    };
    if response.status() != 200 {
        return Vec::new();
    }
    let Ok(raw) = read_limited(response, MAX_ERROR_BODY * 16).await else { return Vec::new() };
    parse_voices(&raw)
}

pub fn parse_voices(raw: &[u8]) -> Vec<Value> {
    let Ok(data) = serde_json::from_slice::<Value>(raw) else { return Vec::new() };
    let list = match &data {
        Value::Array(items) => items.as_slice(),
        _ => data.get("data").or_else(|| data.get("voices")).and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]),
    };
    let mut voices: Vec<Value> = Vec::new();
    for entry in list.iter().take(2000) {
        let id = match entry {
            Value::String(id) => Some(id.as_str()),
            Value::Object(_) => ["id", "voice_id", "name"].iter().find_map(|k| entry.get(*k).and_then(Value::as_str)),
            _ => None,
        };
        let Some(id) = id.map(str::trim).filter(|id| !id.is_empty() && id.len() <= 200) else { continue };
        if voices.iter().any(|v| v["id"] == id) {
            continue;
        }
        let name = entry.get("name").and_then(Value::as_str).unwrap_or(id);
        voices.push(json!({"id": id, "name": name}));
    }
    voices
}

pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/images/generations", post(images_generations))
        .route("/v1/audio/speech", post(audio_speech))
        .route("/v1/audio/voices", get(audio_voices))
        .route("/v1/audio/transcriptions", post(audio_transcriptions).layer(DefaultBodyLimit::max(MAX_TRANSCRIBE_BYTES)))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(state)
}

/// Binds 127.0.0.1 on a free port, prints the one "ready" line Pal Engine waits for and serves
/// until `stop` resolves.
pub async fn serve(state: Shared, stop: impl std::future::Future<Output = ()> + Send + 'static) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    {
        use std::io::Write;
        let line = json!({"event": "ready", "port": port, "version": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL});
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
    info!("Listening on 127.0.0.1:{port}");
    axum::serve(listener, router(state)).with_graceful_shutdown(stop).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_model_uses_the_first_slash_only() {
        assert_eq!(split_model("deepseek/deepseek-chat"), Some(("deepseek", "deepseek-chat")));
        assert_eq!(split_model("openrouter/openai/gpt-4o"), Some(("openrouter", "openai/gpt-4o")));
        assert_eq!(split_model("nope"), None);
        assert_eq!(split_model("/x"), None);
        assert_eq!(split_model("x/"), None);
    }

    #[test]
    fn own_server_voice_lists_in_every_shape() {
        assert_eq!(parse_voices(br#"["a", "b", "a"]"#), vec![json!({"id": "a", "name": "a"}), json!({"id": "b", "name": "b"})]);
        assert_eq!(parse_voices(br#"{"voices": [{"voice_id": "v1", "name": "Anna"}]}"#), vec![json!({"id": "v1", "name": "Anna"})]);
        assert_eq!(parse_voices(br#"{"data": [{"id": "x"}, 5, {"id": ""}]}"#), vec![json!({"id": "x", "name": "x"})]);
        assert!(parse_voices(b"not json").is_empty());
    }

    #[test]
    fn sizes_parse_or_fall_back() {
        assert_eq!(parse_size("512x768"), (512, 768));
        assert_eq!(parse_size("huge"), (1024, 1024));
    }
}
