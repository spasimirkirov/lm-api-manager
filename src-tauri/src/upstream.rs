//! Talking to the user's provider: request headers, the model list, error mapping.

use std::time::Duration;

use bytes::Bytes;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::Provider;
use crate::logging::redact;
use crate::warn;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Non-streaming completions can take minutes on reasoning models.
pub const TOTAL_TIMEOUT: Duration = Duration::from_secs(300);
/// A silent socket is a dead one, also while streaming.
pub const READ_TIMEOUT: Duration = Duration::from_secs(120);
pub const MAX_ERROR_BODY: usize = 64 * 1024;
pub const MAX_MODELS_BODY: usize = 16 * 1024 * 1024;
/// Tries after the first one when the provider is busy (429, 503).
pub const RETRIES: u32 = 2;
/// A longer Retry-After is not waited for: the error goes back to Pal Engine at once.
pub const MAX_RETRY_WAIT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct UpstreamError {
    pub status: u16,
    pub message: String,
    pub code: &'static str,
    pub err_type: &'static str,
}

impl UpstreamError {
    pub fn new(status: u16, message: impl Into<String>, code: &'static str, err_type: &'static str) -> Self {
        UpstreamError { status, message: message.into(), code, err_type }
    }

    pub fn body(&self) -> Value {
        json!({"error": {"message": self.message, "type": self.err_type, "code": self.code}})
    }

    pub fn missing_key(provider: &Provider) -> Self {
        Self::new(401, format!("{} has no API key yet.", provider.name), "missing_api_key", "authentication_error")
    }
}

/// The client for provider APIs. Redirects are not followed: a redirect could carry a key
/// header (x-api-key, xi-api-key) to another host. No cookies are kept.
pub fn api_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("LmApiManager/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

/// For picture addresses a provider answers with: https only, a few redirects, no key ever.
pub fn download_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() == "https" && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .expect("http client")
}

/// How long to wait before trying again, or None to give up and pass on what came back.
/// Only where the provider surely did no work, so nothing is run (and billed) twice: it answered
/// 429 or 503 (busy), or the connection could not be made (tried once more: a server that is
/// off stays off). Never after 500, 502, 504 or a timeout: the request may have run.
pub fn retry_wait(attempt: u32, status: Option<u16>, retry_after: Option<&str>) -> Option<Duration> {
    match status {
        None => (attempt == 0).then_some(Duration::from_millis(500)),
        Some(429 | 503) if attempt < RETRIES => {
            let wait = match retry_after.and_then(|v| v.trim().parse::<f64>().ok()) {
                Some(seconds) if seconds.is_finite() && seconds >= 0.0 => Duration::from_secs_f64(seconds),
                _ => Duration::from_secs(1 << attempt),
            };
            (wait <= MAX_RETRY_WAIT).then_some(wait)
        }
        _ => None,
    }
}

/// `request.send()`, trying again as `retry_wait` allows. Every request here has a body in memory,
/// so it can be cloned; one that cannot is sent once.
pub async fn send_retry(request: reqwest::RequestBuilder) -> Result<reqwest::Response, reqwest::Error> {
    let mut attempt = 0;
    loop {
        let Some(this) = request.try_clone() else {
            return request.send().await;
        };
        let result = this.send().await;
        let wait = match &result {
            Ok(response) => retry_wait(
                attempt,
                Some(response.status().as_u16()),
                response.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()),
            ),
            Err(error) if error.is_connect() => retry_wait(attempt, None, None),
            Err(_) => None,
        };
        let Some(wait) = wait else {
            return result;
        };
        match &result {
            Ok(response) => warn!("Provider busy (HTTP {}), trying again in {:.1} s", response.status().as_u16(), wait.as_secs_f64()),
            Err(_) => warn!("Could not connect, trying again in {:.1} s", wait.as_secs_f64()),
        }
        tokio::time::sleep(wait).await;
        attempt += 1;
    }
}

pub async fn read_limited(mut response: reqwest::Response, limit: usize) -> Result<Bytes, reqwest::Error> {
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        out.extend_from_slice(&chunk);
        if out.len() >= limit {
            out.truncate(limit);
            break;
        }
    }
    Ok(Bytes::from(out))
}

/// The key goes only to its own provider; a server of your own without a key gets none.
pub fn auth_headers(provider: &Provider, key: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let preset = provider.preset();
    if let Some(preset) = preset {
        for (name, value) in preset.headers {
            headers.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
        }
    }
    if key.is_empty() {
        return headers;
    }
    if let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {key}")) {
        value.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, value);
    }
    if let Some(name) = preset.map(|p| p.key_header).filter(|h| !h.is_empty()) {
        if let Ok(mut value) = HeaderValue::from_str(key) {
            value.set_sensitive(true);
            headers.insert(HeaderName::from_static(name), value);
        }
    }
    headers
}

pub fn upstream_url(provider: &Provider, path: &str) -> String {
    format!("{}/{}", provider.base_url, path.trim_start_matches('/'))
}

fn upstream_message(raw: &[u8], keys: &[String]) -> String {
    let Ok(data) = serde_json::from_slice::<Value>(raw) else { return String::new() };
    let error = data.get("error");
    let message = match error {
        Some(Value::Object(map)) => map.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
        Some(Value::String(text)) => text.clone(),
        _ => data.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
    };
    let cut: String = message.chars().take(500).collect();
    redact(&cut, keys)
}

/// Upstream status to a clear error. Auth failures never quote the upstream text: some
/// providers echo part of the key in it.
pub fn map_status(provider: &Provider, status: u16, raw: &[u8], keys: &[String]) -> UpstreamError {
    let name = &provider.name;
    match status {
        401 => UpstreamError::new(
            401,
            format!("{name} rejected the API key. Check it in LM API Manager."),
            "invalid_api_key",
            "authentication_error",
        ),
        402 => UpstreamError::new(
            402,
            format!("{name} needs payment: check the balance or billing of your account."),
            "insufficient_quota",
            "billing_error",
        ),
        403 => UpstreamError::new(
            403,
            format!("{name} refused the request: the key has no access to this model or endpoint."),
            "permission_denied",
            "permission_error",
        ),
        429 => {
            let detail = upstream_message(raw, keys);
            let suffix = if detail.is_empty() { String::new() } else { format!(" {detail}") };
            UpstreamError::new(429, format!("Rate limited by {name}.{suffix}"), "rate_limited", "rate_limit_error")
        }
        500..=599 => UpstreamError::new(
            502,
            format!("{name} is unavailable right now (HTTP {status}). Try again later."),
            "upstream_unavailable",
            "api_error",
        ),
        _ => {
            let detail = upstream_message(raw, keys);
            let detail = if detail.is_empty() { format!("HTTP {status}") } else { detail };
            let status = if (400..600).contains(&status) { status } else { 502 };
            UpstreamError::new(status, format!("{name}: {detail}"), "upstream_error", "invalid_request_error")
        }
    }
}

pub fn connection_error(provider: &Provider, error: &reqwest::Error) -> UpstreamError {
    if error.is_timeout() {
        return UpstreamError::new(504, format!("{} did not answer in time.", provider.name), "upstream_timeout", "api_error");
    }
    if error.is_redirect() || error.status().is_some_and(|s| s.is_redirection()) {
        return UpstreamError::new(
            502,
            format!("{} answered with a redirect. Check the address.", provider.name),
            "upstream_bad_response",
            "api_error",
        );
    }
    UpstreamError::new(
        502,
        format!("Could not reach {}. Check the address and the connection.", provider.name),
        "upstream_unreachable",
        "api_error",
    )
}

/// True only when the provider itself says so: a ":free" model id, or a price of zero for both
/// input and output (OpenRouter's "pricing" field). Nothing is guessed.
pub fn is_free(entry: &Value) -> bool {
    if entry.get("id").and_then(Value::as_str).is_some_and(|id| id.ends_with(":free")) {
        return true;
    }
    let Some(pricing) = entry.get("pricing").and_then(Value::as_object) else { return false };
    let price = |key: &str| -> Option<f64> {
        match pricing.get(key)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    };
    matches!((price("prompt"), price("completion")), (Some(a), Some(b)) if a == 0.0 && b == 0.0)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OfferedModel {
    pub id: String,
    pub free: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GivenModel {
    pub id: String,
    pub free: bool,
    pub services: Vec<String>,
}

pub fn parse_model_list(raw: &[u8], provider: &Provider) -> Result<Vec<OfferedModel>, UpstreamError> {
    let data: Value = serde_json::from_slice(raw).map_err(|_| {
        UpstreamError::new(502, format!("{} sent a model list that is not JSON.", provider.name), "upstream_bad_response", "api_error")
    })?;
    let entries = match &data {
        Value::Array(items) => items.as_slice(),
        Value::Object(_) => data
            .get("data")
            .or_else(|| data.get("models"))
            .and_then(Value::as_array)
            .map(|a| a.as_slice())
            .unwrap_or(&[]),
        _ => &[],
    };
    let mut models: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    for entry in entries {
        let id = match entry {
            Value::String(id) => Some(id.as_str()),
            Value::Object(_) => entry.get("id").and_then(Value::as_str),
            _ => None,
        };
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            let free = models.get(id).copied().unwrap_or(false) || is_free(entry);
            models.insert(id.to_string(), free);
        }
    }
    Ok(models.into_iter().map(|(id, free)| OfferedModel { id, free }).collect())
}

/// The models the provider offers (ids without the prefix), sorted.
pub async fn list_models(client: &reqwest::Client, provider: &Provider, key: &str) -> Result<Vec<OfferedModel>, UpstreamError> {
    if key.is_empty() && !provider.key_optional() {
        return Err(UpstreamError::missing_key(provider));
    }
    if provider.adapter() == "elevenlabs" {
        return crate::elevenlabs::list_models(client, provider, key).await;
    }
    let response = send_retry(
        client.get(upstream_url(provider, "models")).headers(auth_headers(provider, key)).timeout(Duration::from_secs(30)),
    )
    .await
        .map_err(|e| connection_error(provider, &e))?;
    let status = response.status().as_u16();
    let raw = read_limited(response, MAX_MODELS_BODY).await.map_err(|e| connection_error(provider, &e))?;
    if status != 200 {
        let keys = vec![key.to_string()];
        return Err(map_status(provider, status, &raw[..raw.len().min(MAX_ERROR_BODY)], &keys));
    }
    parse_model_list(&raw, provider)
}

/// The models Pal Engine may use: exactly the ticked ones (the provider's list only adds the
/// "free" mark, and when it cannot be asked the ticks alone still work). Nothing ticked: nothing
/// is given, except a provider saved before 0.3.1, whose models are all chat until migrated.
pub async fn provider_models(client: &reqwest::Client, provider: &Provider, key: &str) -> Result<Vec<GivenModel>, UpstreamError> {
    if provider.models.is_empty() {
        if !provider.legacy_all_chat {
            return Ok(Vec::new());
        }
        let offered = list_models(client, provider, key).await?;
        return Ok(offered.into_iter().map(|m| GivenModel { id: m.id, free: m.free, services: vec!["chat".into()] }).collect());
    }
    let offered = list_models(client, provider, key).await.unwrap_or_default();
    let mut ticked = provider.models.clone();
    ticked.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(ticked
        .into_iter()
        .map(|entry| GivenModel {
            free: offered.iter().any(|m| m.id == entry.id && m.free) || entry.id.ends_with(":free"),
            id: entry.id,
            services: entry.services,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(preset: &str) -> Provider {
        Provider {
            id: "p".into(),
            name: "P".into(),
            base_url: "https://p.example/v1".into(),
            kind: "llm".into(),
            preset: preset.into(),
            models: vec![],
            legacy_all_chat: false,
            allow_key_over_http: false,
        }
    }

    #[test]
    fn tries_again_only_when_nothing_ran() {
        assert_eq!(retry_wait(0, Some(429), None), Some(Duration::from_secs(1)));
        assert_eq!(retry_wait(1, Some(503), None), Some(Duration::from_secs(2)));
        assert_eq!(retry_wait(2, Some(429), None), None);
        assert_eq!(retry_wait(0, Some(429), Some("3")), Some(Duration::from_secs(3)));
        assert_eq!(retry_wait(0, Some(429), Some("60")), None);
        for status in [200, 400, 401, 500, 502, 504] {
            assert_eq!(retry_wait(0, Some(status), None), None, "{status}");
        }
        assert_eq!(retry_wait(0, None, None), Some(Duration::from_millis(500)));
        assert_eq!(retry_wait(1, None, None), None);
    }

    #[test]
    fn free_only_when_the_provider_says_so() {
        assert!(is_free(&json!({"id": "x:free"})));
        assert!(is_free(&json!({"id": "x", "pricing": {"prompt": "0", "completion": "0"}})));
        assert!(!is_free(&json!({"id": "x", "pricing": {"prompt": "0", "completion": "0.1"}})));
        assert!(!is_free(&json!({"id": "x"})));
    }

    #[test]
    fn auth_errors_never_quote_the_upstream_text() {
        let raw = br#"{"error": {"message": "bad key sk-abcdefghijklmnop"}}"#;
        let error = map_status(&provider("custom"), 401, raw, &[]);
        assert_eq!(error.code, "invalid_api_key");
        assert!(!error.message.contains("sk-"));
        let error = map_status(&provider("custom"), 400, raw, &[]);
        assert!(error.message.contains("[redacted]") && !error.message.contains("sk-abc"));
        assert_eq!(map_status(&provider("custom"), 503, b"", &[]).status, 502);
    }

    #[test]
    fn no_key_no_auth_header_and_anthropic_gets_its_own() {
        assert!(auth_headers(&provider("custom"), "").get("authorization").is_none());
        let headers = auth_headers(&provider("anthropic"), "sk-ant-123456789");
        assert_eq!(headers.get("x-api-key").unwrap(), "sk-ant-123456789");
        assert_eq!(headers.get("anthropic-version").unwrap(), "2023-06-01");
        assert!(headers.get("authorization").unwrap().is_sensitive());
    }

    #[test]
    fn model_lists_in_every_shape() {
        let p = provider("custom");
        let list = parse_model_list(br#"{"data": [{"id": "b"}, {"id": "a:free"}, "c", {"id": "b"}]}"#, &p).unwrap();
        assert_eq!(list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["a:free", "b", "c"]);
        assert!(list[0].free);
        assert!(parse_model_list(b"nope", &p).is_err());
    }
}
