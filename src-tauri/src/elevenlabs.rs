//! ElevenLabs is not OpenAI-compatible: a small adapter for text-to-speech only.
//! Auth is the `xi-api-key` header (the key goes in no other header). Endpoints (official API
//! reference): POST /v1/text-to-speech/{voice_id}?output_format=..., GET /v2/voices, GET /v1/models.

use std::time::Duration;

use bytes::Bytes;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{json, Map, Value};

use crate::config::Provider;
use crate::upstream::{
    connection_error, map_status, read_limited, send_retry, upstream_url, OfferedModel, UpstreamError, MAX_ERROR_BODY,
    MAX_MODELS_BODY,
};

const SPEECH_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_AUDIO_BYTES: usize = 64 * 1024 * 1024;
const VOICE_PAGES: usize = 5;

fn headers(key: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(mut value) = HeaderValue::from_str(key) {
        value.set_sensitive(true);
        headers.insert("xi-api-key", value);
    }
    headers
}

/// Path segment encoding for a voice id.
fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>().replace('+', "%20")
}

async fn get_json(client: &reqwest::Client, provider: &Provider, key: &str, path: &str) -> Result<Value, UpstreamError> {
    let response = send_retry(client.get(upstream_url(provider, path)).headers(headers(key)).timeout(Duration::from_secs(30)))
        .await
        .map_err(|e| connection_error(provider, &e))?;
    let status = response.status().as_u16();
    let raw = read_limited(response, MAX_MODELS_BODY).await.map_err(|e| connection_error(provider, &e))?;
    if status != 200 {
        return Err(map_status(provider, status, &raw[..raw.len().min(MAX_ERROR_BODY)], &[key.to_string()]));
    }
    serde_json::from_slice(&raw).map_err(|_| {
        UpstreamError::new(502, format!("{} sent an answer that is not JSON.", provider.name), "upstream_bad_response", "api_error")
    })
}

pub async fn list_models(client: &reqwest::Client, provider: &Provider, key: &str) -> Result<Vec<OfferedModel>, UpstreamError> {
    let data = get_json(client, provider, key, "v1/models").await?;
    let mut ids: Vec<String> = data
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter(|m| m.get("can_do_text_to_speech").and_then(Value::as_bool).unwrap_or(true))
        .filter_map(|m| m.get("model_id").and_then(Value::as_str).map(String::from))
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids.into_iter().map(|id| OfferedModel { id, free: false }).collect())
}

fn voice(entry: &Value) -> Option<Value> {
    let id = entry.get("voice_id")?.as_str()?;
    let labels = entry.get("labels").and_then(Value::as_object);
    let label = |name: &str| labels.and_then(|l| l.get(name)).and_then(Value::as_str).filter(|s| !s.is_empty());
    let language = label("language").or_else(|| {
        entry.get("verified_languages")?.as_array()?.first()?.get("language")?.as_str().filter(|s| !s.is_empty())
    });
    let mut item = Map::new();
    item.insert("id".into(), json!(id));
    item.insert("name".into(), json!(entry.get("name").and_then(Value::as_str).unwrap_or(id)));
    for (field, value) in [
        ("language", language),
        ("gender", label("gender")),
        ("preview_url", entry.get("preview_url").and_then(Value::as_str).filter(|s| !s.is_empty())),
    ] {
        if let Some(value) = value {
            item.insert(field.into(), json!(value));
        }
    }
    Some(Value::Object(item))
}

pub async fn list_voices(client: &reqwest::Client, provider: &Provider, key: &str) -> Result<Vec<Value>, UpstreamError> {
    let mut voices = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..VOICE_PAGES {
        let mut path = "v2/voices?page_size=100".to_string();
        if let Some(token) = &token {
            path.push_str(&format!("&next_page_token={}", encode(token)));
        }
        let data = get_json(client, provider, key, &path).await?;
        for entry in data.get("voices").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
            if let Some(item) = voice(entry) {
                voices.push(item);
            }
        }
        token = data.get("next_page_token").and_then(Value::as_str).map(String::from);
        if !data.get("has_more").and_then(Value::as_bool).unwrap_or(false) || token.is_none() {
            break;
        }
    }
    Ok(voices)
}

/// (audio, content type).
pub async fn speech(
    client: &reqwest::Client,
    provider: &Provider,
    key: &str,
    model: &str,
    text: &str,
    voice_id: &str,
    format: &str,
    speed: Option<f64>,
) -> Result<(Bytes, &'static str), UpstreamError> {
    let (output_format, content_type) = if format == "wav" { ("wav_24000", "audio/wav") } else { ("mp3_44100_128", "audio/mpeg") };
    let mut body = json!({"text": text, "model_id": model});
    if let Some(speed) = speed {
        body["voice_settings"] = json!({"speed": speed});
    }
    let url = format!("{}?output_format={output_format}", upstream_url(provider, &format!("v1/text-to-speech/{}", encode(voice_id))));
    let response = send_retry(client.post(url).headers(headers(key)).json(&body).timeout(SPEECH_TIMEOUT))
        .await
        .map_err(|e| connection_error(provider, &e))?;
    let status = response.status().as_u16();
    if status != 200 {
        let raw = read_limited(response, MAX_ERROR_BODY).await.unwrap_or_default();
        return Err(map_status(provider, status, &raw, &[key.to_string()]));
    }
    let audio = read_limited(response, MAX_AUDIO_BYTES).await.map_err(|e| connection_error(provider, &e))?;
    Ok((audio, content_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voices_take_the_language_from_labels_or_verified_languages() {
        let item = voice(&json!({"voice_id": "v1", "name": "Rachel", "labels": {"gender": "female"},
            "verified_languages": [{"language": "en"}], "preview_url": "https://x/y.mp3"}))
        .unwrap();
        assert_eq!(item, json!({"id": "v1", "name": "Rachel", "language": "en", "gender": "female", "preview_url": "https://x/y.mp3"}));
        assert!(voice(&json!({"name": "no id"})).is_none());
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
    }
}
