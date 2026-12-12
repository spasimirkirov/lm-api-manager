//! The gateway end to end: a fake provider on 127.0.0.1, the real router in front of it.

use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::config::{save_providers, ModelEntry, Provider, ProviderStore};
use crate::server::{router, AppState};
use crate::vault::{MemoryVault, Vault};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const KEY_A: &str = "sk-aaaaaaaaaaaaaaaa";
const KEY_B: &str = "sk-bbbbbbbbbbbbbbbb";

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<(String, HeaderMap, Bytes)>>>);

impl Seen {
    fn last(&self) -> (String, HeaderMap, Bytes) {
        self.0.lock().unwrap().last().cloned().expect("a request reached the provider")
    }
    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

async fn fake(State(seen): State<Seen>, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    seen.0.lock().unwrap().push((uri.path().to_string(), headers.clone(), body.clone()));
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    match uri.path() {
        "/v1/models" => Json(json!({"data": [{"id": "m1"}, {"id": "m2:free"}, {"id": "img"}]})).into_response(),
        "/v1/chat/completions" if request["model"] == "fail401" => {
            (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": format!("bad key {KEY_A}")}}))).into_response()
        }
        // Busy once (429), then answers: the gateway tries again.
        "/v1/chat/completions" if request["model"] == "busy" => {
            let tries = seen.0.lock().unwrap().iter().filter(|(_, _, b)| b.windows(6).any(|w| w == b"\"busy\"")).count();
            if tries == 1 {
                (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "0")], Json(json!({"error": {"message": "slow down"}}))).into_response()
            } else {
                Json(json!({"ok": true, "tries": tries})).into_response()
            }
        }
        "/v1/chat/completions" if request["model"] == "broken" => {
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": {"message": "oops"}}))).into_response()
        }
        "/v1/chat/completions" if request["stream"] == true => (
            [("content-type", "text/event-stream"), ("set-cookie", "a=b")],
            "data: {\"x\":1}\n\ndata: [DONE]\n\n",
        )
            .into_response(),
        "/v1/chat/completions" => Json(json!({"ok": true, "model": request["model"]})).into_response(),
        "/v1/images/generations" => Json(json!({"data": [{"b64_json": "aGk="}]})).into_response(),
        "/v1/audio/speech" => ([("content-type", "audio/mpeg")], "ID3audio").into_response(),
        "/v1/audio/transcriptions" => Json(json!({"text": " szia, hogy vagy? "})).into_response(),
        path if path.starts_with("/v1/text-to-speech/") => ([("content-type", "audio/mpeg")], "ID3eleven").into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn start_fake() -> (String, Seen) {
    let seen = Seen::default();
    let app = Router::new()
        .route("/v1/models", get(fake))
        .route("/v1/{*rest}", post(fake))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (address, seen)
}

fn provider(id: &str, preset: &str, base_url: &str, models: &[(&str, &[&str])]) -> Provider {
    Provider {
        id: id.into(),
        name: id.to_uppercase(),
        base_url: base_url.into(),
        kind: "llm".into(),
        preset: preset.into(),
        models: models
            .iter()
            .map(|(id, services)| ModelEntry { id: id.to_string(), services: services.iter().map(|s| s.to_string()).collect() })
            .collect(),
        legacy_all_chat: false,
        allow_key_over_http: false,
    }
}

struct Gateway {
    url: String,
    client: reqwest::Client,
}

impl Gateway {
    fn post(&self, path: &str, body: Value) -> reqwest::RequestBuilder {
        self.client.post(format!("{}{path}", self.url)).bearer_auth(TOKEN).json(&body)
    }
    fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.client.get(format!("{}{path}", self.url)).bearer_auth(TOKEN)
    }
}

async fn start_gateway(providers: Vec<Provider>, keys: &[(&str, &str)]) -> Gateway {
    let dir = std::env::temp_dir().join(format!("lmapi-gw-{}", rand::random::<u64>()));
    let path = dir.join("providers.json");
    save_providers(&providers, &path).unwrap();
    let vault: Arc<dyn Vault> = Arc::new(MemoryVault::with(keys));
    let state = AppState::new(ProviderStore::new(vault, path), TOKEN.into()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    Gateway { url, client: reqwest::Client::new() }
}

#[tokio::test]
async fn the_token_is_required_and_browsers_are_refused() {
    let gw = start_gateway(vec![], &[]).await;
    let none = gw.client.get(format!("{}/health", gw.url)).send().await.unwrap();
    assert_eq!(none.status(), 401);
    let wrong = gw.client.get(format!("{}/health", gw.url)).bearer_auth("x".repeat(32)).send().await.unwrap();
    assert_eq!(wrong.status(), 401);
    let browser = gw.get("/health").header("Origin", "https://evil.example").send().await.unwrap();
    assert_eq!(browser.status(), 403);
    assert!(browser.headers().get("access-control-allow-origin").is_none());
    let ok: Value = gw.get("/health").send().await.unwrap().json().await.unwrap();
    assert_eq!(ok["status"], "ok");
    assert!(AppState::new(ProviderStore::new(Arc::new(MemoryVault::default()), "x".into()), "short".into()).is_err());
}

#[tokio::test]
async fn models_are_only_the_ticked_ones_with_the_prefix() {
    let (fake_url, _) = start_fake().await;
    let base = format!("{fake_url}/v1");
    let gw = start_gateway(
        vec![
            provider("a", "custom", &base, &[("m2:free", &["chat", "vision"]), ("img", &["images"])]),
            provider("b", "custom", &base, &[]),
            provider("down", "custom", "http://127.0.0.1:1/v1", &[("x", &["chat"])]),
        ],
        &[("a", KEY_A), ("b", KEY_B)],
    )
    .await;
    let list: Value = gw.get("/v1/models").send().await.unwrap().json().await.unwrap();
    let ids: Vec<&str> = list["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    // "down" cannot be asked, but its ticks still count.
    assert_eq!(ids, vec!["a/img", "a/m2:free", "down/x"]);
    assert_eq!(list["data"][1]["free"], true);
    assert_eq!(list["data"][1]["services"], json!(["chat", "vision"]));
    assert_eq!(list["data"][0]["owned_by"], "A");
}

#[tokio::test]
async fn chat_goes_to_the_prefix_provider_with_only_its_key() {
    let (fake_url, seen) = start_fake().await;
    let base = format!("{fake_url}/v1");
    let gw = start_gateway(
        vec![provider("a", "custom", &base, &[("m1", &["chat"])]), provider("b", "custom", &base, &[("m1", &["chat"])])],
        &[("a", KEY_A), ("b", KEY_B)],
    )
    .await;
    let answer: Value = gw.post("/v1/chat/completions", json!({"model": "b/m1", "messages": []})).send().await.unwrap().json().await.unwrap();
    assert_eq!(answer["model"], "m1");
    let (path, headers, body) = seen.last();
    assert_eq!(path, "/v1/chat/completions");
    assert_eq!(headers.get("authorization").unwrap(), &format!("Bearer {KEY_B}"));
    assert!(!String::from_utf8_lossy(&body).contains(KEY_A));
    // Not ticked, or ticked for something else: refused before the provider is asked.
    let before = seen.count();
    let missing = gw.post("/v1/chat/completions", json!({"model": "a/other"})).send().await.unwrap();
    assert_eq!(missing.status(), 404);
    let unknown = gw.post("/v1/chat/completions", json!({"model": "zzz/m1"})).send().await.unwrap();
    assert_eq!(unknown.status(), 404);
    let bad = gw.post("/v1/chat/completions", json!({"model": "nomodel"})).send().await.unwrap();
    assert_eq!(bad.status(), 400);
    assert_eq!(seen.count(), before);
}

#[tokio::test]
async fn a_stream_is_passed_through_without_cookies() {
    let (fake_url, _) = start_fake().await;
    let gw = start_gateway(vec![provider("a", "custom", &format!("{fake_url}/v1"), &[("m1", &["chat"])])], &[("a", KEY_A)]).await;
    let response = gw.post("/v1/chat/completions", json!({"model": "a/m1", "stream": true})).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers().get("content-type").unwrap(), "text/event-stream");
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-cache");
    assert!(response.headers().get("set-cookie").is_none());
    assert_eq!(response.text().await.unwrap(), "data: {\"x\":1}\n\ndata: [DONE]\n\n");
}

#[tokio::test]
async fn provider_errors_are_mapped_and_never_carry_the_key() {
    let (fake_url, _) = start_fake().await;
    let base = format!("{fake_url}/v1");
    let gw = start_gateway(
        vec![
            provider("a", "custom", &base, &[("fail401", &["chat"])]),
            provider("down", "custom", "http://127.0.0.1:1/v1", &[("m1", &["chat"])]),
            provider("ds", "deepseek", "https://api.deepseek.com/v1", &[("m1", &["chat"])]),
        ],
        &[("a", KEY_A)],
    )
    .await;
    let response = gw.post("/v1/chat/completions", json!({"model": "a/fail401"})).send().await.unwrap();
    assert_eq!(response.status(), 401);
    let text = response.text().await.unwrap();
    assert!(text.contains("invalid_api_key") && !text.contains(KEY_A), "{text}");
    let down: Value = gw.post("/v1/chat/completions", json!({"model": "down/m1"})).send().await.unwrap().json().await.unwrap();
    assert_eq!(down["error"]["code"], "upstream_unreachable");
    let no_key: Value = gw.post("/v1/chat/completions", json!({"model": "ds/m1"})).send().await.unwrap().json().await.unwrap();
    assert_eq!(no_key["error"]["code"], "missing_api_key");
}

#[tokio::test]
async fn a_network_server_needs_no_key_and_a_key_never_goes_over_plain_http_unasked() {
    let (fake_url, seen) = start_fake().await;
    let gw = start_gateway(
        vec![
            provider("laptop", "lmstudio-network", &format!("{fake_url}/v1"), &[("m1", &["chat"])]),
            provider("lan", "ollama-network", "http://192.168.250.250:11434/v1", &[("m1", &["chat"])]),
        ],
        &[("lan", KEY_A)],
    )
    .await;
    let ok = gw.post("/v1/chat/completions", json!({"model": "laptop/m1"})).send().await.unwrap();
    assert_eq!(ok.status(), 200);
    assert!(seen.last().1.get("authorization").is_none());
    let refused: Value = gw.post("/v1/chat/completions", json!({"model": "lan/m1"})).send().await.unwrap().json().await.unwrap();
    assert_eq!(refused["error"]["code"], "insecure_key");
}

#[tokio::test]
async fn pictures_and_speech() {
    let (fake_url, seen) = start_fake().await;
    let base = format!("{fake_url}/v1");
    let gw = start_gateway(
        vec![
            provider("a", "openai", &base, &[("gpt-image-1", &["images"]), ("dall-e-3", &["images"]), ("tts-1", &["tts"])]),
            provider("el", "elevenlabs", &fake_url, &[("eleven_v3", &["tts"])]),
        ],
        &[("a", KEY_A), ("el", KEY_B)],
    )
    .await;
    let image: Value = gw.post("/v1/images/generations", json!({"model": "a/gpt-image-1", "prompt": "cat"})).send().await.unwrap().json().await.unwrap();
    assert_eq!(image["data"][0]["b64_json"], "aGk=");
    let sent: Value = serde_json::from_slice(&seen.last().2).unwrap();
    assert!(sent.get("response_format").is_none());
    gw.post("/v1/images/generations", json!({"model": "a/dall-e-3", "prompt": "cat"})).send().await.unwrap();
    let sent: Value = serde_json::from_slice(&seen.last().2).unwrap();
    assert_eq!(sent["response_format"], "b64_json");
    // A chat model cannot make pictures; a picture model cannot chat.
    let wrong = gw.post("/v1/chat/completions", json!({"model": "a/dall-e-3"})).send().await.unwrap();
    assert_eq!(wrong.status(), 404);

    let speech = gw.post("/v1/audio/speech", json!({"model": "a/tts-1", "input": "hi", "voice": "nova"})).send().await.unwrap();
    assert_eq!(speech.headers().get("content-type").unwrap(), "audio/mpeg");
    assert_eq!(speech.bytes().await.unwrap(), "ID3audio");
    let voices: Value = gw.get("/v1/audio/voices?model=a/tts-1").send().await.unwrap().json().await.unwrap();
    assert!(voices["data"].as_array().unwrap().iter().any(|v| v["id"] == "nova"));

    let eleven = gw.post("/v1/audio/speech", json!({"model": "el/eleven_v3", "input": "hi", "voice": "v 1"})).send().await.unwrap();
    assert_eq!(eleven.bytes().await.unwrap(), "ID3eleven");
    let (path, headers, _) = seen.last();
    assert_eq!(path, "/v1/text-to-speech/v%201");
    assert_eq!(headers.get("xi-api-key").unwrap(), KEY_B);
    assert!(headers.get("authorization").is_none());
}

#[tokio::test]
async fn a_busy_provider_is_tried_again_but_a_failed_request_is_not() {
    let (fake_url, seen) = start_fake().await;
    let gw = start_gateway(
        vec![provider("a", "custom", &format!("{fake_url}/v1"), &[("busy", &["chat"]), ("broken", &["chat"])])],
        &[],
    )
    .await;
    let answer: Value = gw.post("/v1/chat/completions", json!({"model": "a/busy"})).send().await.unwrap().json().await.unwrap();
    assert_eq!(answer["tries"], 2);
    let before = seen.count();
    let failed = gw.post("/v1/chat/completions", json!({"model": "a/broken"})).send().await.unwrap();
    assert_eq!(failed.status(), 502);
    assert_eq!(seen.count(), before + 1, "a 500 may have run the request: never sent twice");
}

#[tokio::test]
async fn the_purpose_goes_to_own_servers_only() {
    let (fake_url, seen) = start_fake().await;
    let base = format!("{fake_url}/v1");
    let gw = start_gateway(
        vec![
            provider("own", "lmstudio-local", &base, &[("m1", &["chat"])]),
            provider("cloud", "openai", &base, &[("m1", &["chat"])]),
        ],
        &[("cloud", KEY_B)],
    )
    .await;
    let send = |model: &str, purpose: &str| {
        gw.post("/v1/chat/completions", json!({"model": model, "messages": []})).header("X-Pal-Purpose", purpose.to_string()).send()
    };

    assert_eq!(send("own/m1", "summary").await.unwrap().status(), 200);
    assert_eq!(seen.last().1.get("x-pal-purpose").unwrap(), "summary");

    assert_eq!(send("cloud/m1", "summary").await.unwrap().status(), 200);
    assert!(seen.last().1.get("x-pal-purpose").is_none());

    // Anything but a short lowercase word is dropped.
    assert_eq!(send("own/m1", "Summary; x=1").await.unwrap().status(), 200);
    assert!(seen.last().1.get("x-pal-purpose").is_none());
}

#[tokio::test]
async fn a_recording_goes_to_the_hearing_model_as_multipart() {
    let (fake_url, seen) = start_fake().await;
    let base = format!("{fake_url}/v1");
    let gw = start_gateway(
        vec![
            provider("own", "tts-server", &base, &[("whisper-large-v3", &["stt"]), ("kokoro", &["tts"])]),
            provider("cloud", "openai", &base, &[("whisper-1", &["stt"])]),
        ],
        &[("cloud", KEY_B)],
    )
    .await;
    let send = |model: &str| {
        gw.client
            .post(format!("{}/v1/audio/transcriptions?model={model}&language=HU&prompt=Suki", gw.url))
            .bearer_auth(TOKEN)
            .header("content-type", "audio/wav")
            .header("X-Pal-Purpose", "transcription")
            .body(b"RIFFfakewav".to_vec())
            .send()
    };

    let reply: Value = send("own/whisper-large-v3").await.unwrap().json().await.unwrap();
    assert_eq!(reply["text"], "szia, hogy vagy?");
    let (path, headers, body) = seen.last();
    assert_eq!(path, "/v1/audio/transcriptions");
    assert!(headers.get("content-type").unwrap().to_str().unwrap().starts_with("multipart/form-data"));
    assert_eq!(headers.get("x-pal-purpose").unwrap(), "transcription");
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("RIFFfakewav"));
    assert!(text.contains("name=\"model\"\r\n\r\nwhisper-large-v3"));
    assert!(text.contains("name=\"language\"\r\n\r\nhu"));
    assert!(text.contains("name=\"prompt\"\r\n\r\nSuki"));

    // An online account gets its key, not the purpose.
    send("cloud/whisper-1").await.unwrap();
    let (_, headers, _) = seen.last();
    assert_eq!(headers.get("authorization").unwrap(), &format!("Bearer {KEY_B}"));
    assert!(headers.get("x-pal-purpose").is_none());

    // A model not ticked for Hearing is refused.
    let before = seen.count();
    assert_eq!(send("own/kokoro").await.unwrap().status(), 404);
    assert_eq!(seen.count(), before);
}
