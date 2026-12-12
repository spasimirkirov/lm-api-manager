//! The provider list (no secrets, providers.json) and the server's view of it.
//!
//! The list lives in %APPDATA%\PalEngine\lm-api-manager\providers.json (the same file and format
//! as the Python versions up to 0.3.1, so an update keeps everything). Keys are never in it: they
//! are in the Windows Credential Manager (vault.rs).

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::{Host, Url};

use crate::presets::{preset_for, preset_services, Preset};
use crate::vault::Vault;

pub const SERVICES: [&str; 5] = ["chat", "vision", "tts", "images", "stt"];
pub const FILE_VERSION: u64 = 2;
const CONFIG_DIR_NAME: &str = "lm-api-manager";
const LEGACY_CONFIG_DIR_NAME: &str = "lm-open-ai-provider";
/// The longest key the Credential Manager holds (2560 bytes as UTF-16).
pub const MAX_KEY_CHARS: usize = 1200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub services: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(rename = "type", default = "default_type")]
    pub kind: String,
    #[serde(default = "default_preset")]
    pub preset: String,
    /// Ticked models. Only these are given to Pal Engine.
    #[serde(default)]
    pub models: Vec<ModelEntry>,
    /// A provider saved before 0.3.1 with no ticks (it meant "all models, as chat").
    #[serde(default)]
    pub legacy_all_chat: bool,
    /// The user agreed to send the key over plain http to a computer in the home network.
    #[serde(default)]
    pub allow_key_over_http: bool,
}

fn default_type() -> String {
    "llm".into()
}

fn default_preset() -> String {
    "custom".into()
}

impl Provider {
    pub fn preset(&self) -> Option<&'static Preset> {
        preset_for(&self.preset)
    }

    pub fn model_services(&self, model_id: &str) -> Option<&[String]> {
        self.models.iter().find(|m| m.id == model_id).map(|m| m.services.as_slice())
    }

    pub fn adapter(&self) -> &'static str {
        self.preset().map(|p| p.adapter).unwrap_or("")
    }

    pub fn key_optional(&self) -> bool {
        self.preset().map(|p| p.key_optional).unwrap_or(true)
    }

    /// Plain http to a computer other than this one: a key may cross the network in clear text.
    pub fn is_http_remote(&self) -> bool {
        Url::parse(&self.base_url)
            .map(|url| url.scheme() == "http" && host_kind(&url) != HostKind::Loopback)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    Loopback,
    /// A home or office network: private and link-local addresses, CGNAT (Tailscale), ".local".
    Private,
    Public,
}

fn ip_kind(ip: IpAddr) -> HostKind {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            if v4.is_loopback() {
                HostKind::Loopback
            } else if v4.is_private() || v4.is_link_local() || (a == 100 && (64..128).contains(&b)) {
                HostKind::Private
            } else {
                HostKind::Public
            }
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                HostKind::Loopback
            } else if let Some(v4) = v6.to_ipv4_mapped() {
                ip_kind(IpAddr::V4(v4))
            } else {
                let first = v6.segments()[0];
                // fc00::/7 unique local, fe80::/10 link-local
                if (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80 {
                    HostKind::Private
                } else {
                    HostKind::Public
                }
            }
        }
    }
}

pub fn host_kind(url: &Url) -> HostKind {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip_kind(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => ip_kind(IpAddr::V6(ip)),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            if name == "localhost" {
                HostKind::Loopback
            } else if !name.contains('.')
                || [".local", ".lan", ".home.arpa", ".internal"].iter().any(|s| name.ends_with(s))
            {
                // A computer name ("laptop") or a home-network name.
                HostKind::Private
            } else {
                HostKind::Public
            }
        }
        None => HostKind::Public,
    }
}

/// https everywhere; plain http only for this computer and the home network (a server there
/// rarely has a certificate). Never http to the internet.
pub fn normalize_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/').to_string();
    let url = Url::parse(&trimmed).map_err(|_| "The address must start with https:// or http://".to_string())?;
    if !matches!(url.scheme(), "https" | "http") || url.host().is_none() {
        return Err("The address must start with https:// or http://".into());
    }
    if url.scheme() == "http" && host_kind(&url) == HostKind::Public {
        return Err("Internet addresses must use https:// (http:// only for this computer or your home network)".into());
    }
    if url.query().is_some() || url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return Err("The address must not contain a query, a fragment or a user name and password".into());
    }
    Ok(trimmed)
}

fn id_pattern() -> Regex {
    Regex::new(r"^[a-z0-9][a-z0-9-]{0,39}$").unwrap()
}

pub fn slugify(name: &str) -> String {
    let lower = name.to_lowercase();
    let slug = Regex::new(r"[^a-z0-9]+").unwrap().replace_all(&lower, "-");
    let slug = slug.trim_matches('-');
    let cut: String = slug.chars().take(40).collect();
    let cut = cut.trim_matches('-').to_string();
    if cut.is_empty() { "provider".into() } else { cut }
}

pub fn unique_id(name: &str, taken: &[String]) -> String {
    let base = slugify(name);
    let mut candidate = base.clone();
    let mut n = 2;
    while taken.iter().any(|t| t == &candidate) {
        let suffix = format!("-{n}");
        let keep: String = base.chars().take(40 - suffix.len()).collect();
        candidate = format!("{keep}{suffix}");
        n += 1;
    }
    candidate
}

/// Valid, ordered services; vision always comes with chat; nothing left means chat.
pub fn normalize_services(raw: &[String]) -> Vec<String> {
    let mut wanted: Vec<&str> = SERVICES.iter().copied().filter(|s| raw.iter().any(|r| r == s)).collect();
    if wanted.contains(&"vision") && !wanted.contains(&"chat") {
        wanted.push("chat");
    }
    let ordered: Vec<String> = SERVICES.iter().filter(|s| wanted.contains(s)).map(|s| s.to_string()).collect();
    if ordered.is_empty() { vec!["chat".into()] } else { ordered }
}

/// The registered models from the file. The old format was a plain list of ids: chat models.
pub fn normalize_models(raw: &Value) -> Vec<ModelEntry> {
    let mut models: Vec<ModelEntry> = Vec::new();
    for item in raw.as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let (id, services) = match item {
            Value::String(id) => (id.clone(), vec!["chat".to_string()]),
            Value::Object(map) => match map.get("id").and_then(Value::as_str) {
                Some(id) => {
                    let services: Vec<String> = map
                        .get("services")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                    (id.to_string(), normalize_services(&services))
                }
                None => continue,
            },
            _ => continue,
        };
        let id = id.trim().to_string();
        if !id.is_empty() && !models.iter().any(|m| m.id == id) {
            models.push(ModelEntry { id, services });
        }
    }
    models
}

pub fn validate_provider(mut provider: Provider) -> Result<Provider, String> {
    if !id_pattern().is_match(&provider.id) {
        return Err(format!("Invalid provider id: {:?}", provider.id));
    }
    provider.name = provider.name.trim().to_string();
    if provider.name.is_empty() {
        return Err("The provider needs a name".into());
    }
    if provider.kind != "llm" {
        return Err(format!("Unsupported provider type: {}", provider.kind));
    }
    if preset_for(&provider.preset).is_none() {
        provider.preset = "custom".into();
    }
    provider.base_url = normalize_base_url(&provider.base_url)?;
    let models = serde_json::to_value(&provider.models).unwrap_or(Value::Null);
    provider.models = normalize_models(&models);
    if !provider.is_http_remote() {
        provider.allow_key_over_http = false;
    }
    Ok(provider)
}

fn palengine_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("PalEngine")
}

pub fn config_dir() -> PathBuf {
    match std::env::var_os("LM_PROVIDER_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => palengine_dir().join(CONFIG_DIR_NAME),
    }
}

/// Copy the list of "LM OpenAI Provider" (before 0.2.0) when the new folder has none yet.
pub fn migrate_legacy_providers(new_dir: &Path, old_dir: &Path) -> bool {
    let (new_file, old_file) = (new_dir.join("providers.json"), old_dir.join("providers.json"));
    if new_file.exists() || !old_file.is_file() {
        return false;
    }
    std::fs::create_dir_all(new_dir).is_ok() && std::fs::copy(&old_file, &new_file).is_ok()
}

pub fn providers_path() -> PathBuf {
    let dir = config_dir();
    if std::env::var_os("LM_PROVIDER_HOME").is_none() {
        migrate_legacy_providers(&dir, &palengine_dir().join(LEGACY_CONFIG_DIR_NAME));
    }
    dir.join("providers.json")
}

pub fn load_providers(path: &Path) -> Vec<Provider> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(data) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
    let old_file = data.get("version").and_then(Value::as_u64).unwrap_or(1) < 2;
    let mut providers: Vec<Provider> = Vec::new();
    for entry in data.get("providers").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
        let text = |key: &str, default: &str| entry.get(key).and_then(Value::as_str).unwrap_or(default).to_string();
        let candidate = Provider {
            id: text("id", ""),
            name: text("name", ""),
            base_url: text("base_url", ""),
            kind: text("type", "llm"),
            preset: text("preset", "custom"),
            models: normalize_models(entry.get("models").unwrap_or(&Value::Null)),
            legacy_all_chat: false,
            allow_key_over_http: entry.get("allow_key_over_http").and_then(Value::as_bool).unwrap_or(false),
        };
        let Ok(mut provider) = validate_provider(candidate) else { continue };
        let legacy_flag = entry.get("legacy_all_chat").and_then(Value::as_bool).unwrap_or(false);
        if provider.models.is_empty() && preset_services(&provider.preset).contains(&"chat") && (legacy_flag || old_file) {
            provider.legacy_all_chat = true;
        }
        if providers.iter().any(|p| p.id == provider.id) {
            continue;
        }
        providers.push(provider);
    }
    providers
}

/// Atomic write: the running server never reads a half-written file.
pub fn save_providers(providers: &[Provider], path: &Path) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let payload = json!({ "version": FILE_VERSION, "providers": providers });
    let tmp = dir.join(format!(".providers-{}.json", rand::random::<u64>()));
    let text = serde_json::to_string_pretty(&payload).map_err(std::io::Error::other)?;
    if let Err(error) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

/// Once, for a provider that had no ticks before 0.3.1: tick all its known models for chat.
/// Re-reads the file so a newer save from the settings window is never overwritten.
pub fn migrate_legacy_ticks(path: &Path, provider_id: &str, model_ids: &[String]) -> bool {
    let ids: Vec<Value> = model_ids.iter().filter(|m| !m.is_empty()).map(|m| Value::String(m.clone())).collect();
    if ids.is_empty() {
        return false;
    }
    let mut providers = load_providers(path);
    let Some(provider) = providers.iter_mut().find(|p| p.id == provider_id && p.legacy_all_chat && p.models.is_empty())
    else {
        return false;
    };
    provider.models = normalize_models(&Value::Array(ids));
    provider.legacy_all_chat = false;
    save_providers(&providers, path).is_ok()
}

/// What the settings window may show of a key: its last four characters.
pub fn key_hint(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() >= 8 {
        format!("••••{}", chars[chars.len() - 4..].iter().collect::<String>())
    } else if chars.is_empty() {
        String::new()
    } else {
        "••••".into()
    }
}

struct StoreState {
    mtime: Option<Option<SystemTime>>,
    providers: Vec<Provider>,
    keys: HashMap<String, String>,
}

/// The server's view of the providers: reloaded when the settings window saves the file (mtime
/// check per request); keys are read from the vault on reload and kept in memory.
pub struct ProviderStore {
    path: PathBuf,
    vault: Arc<dyn Vault>,
    state: Mutex<StoreState>,
}

impl ProviderStore {
    pub fn new(vault: Arc<dyn Vault>, path: PathBuf) -> Self {
        ProviderStore {
            path,
            vault,
            state: Mutex::new(StoreState { mtime: None, providers: Vec::new(), keys: HashMap::new() }),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn refresh(&self) {
        let mtime = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        let mut state = self.state.lock().unwrap();
        if state.mtime == Some(mtime) {
            return;
        }
        let providers = load_providers(&self.path);
        state.keys = providers.iter().map(|p| (p.id.clone(), self.vault.get(&p.id).unwrap_or_default())).collect();
        state.providers = providers;
        state.mtime = Some(mtime);
        crate::logging::set_secrets(state.keys.values().filter(|k| !k.is_empty()).cloned().collect());
    }

    pub fn providers(&self) -> Vec<Provider> {
        self.refresh();
        self.state.lock().unwrap().providers.clone()
    }

    pub fn get(&self, id: &str) -> Option<Provider> {
        self.refresh();
        self.state.lock().unwrap().providers.iter().find(|p| p.id == id).cloned()
    }

    pub fn key(&self, id: &str) -> String {
        self.state.lock().unwrap().keys.get(id).cloned().unwrap_or_default()
    }

    pub fn all_keys(&self) -> Vec<String> {
        self.state.lock().unwrap().keys.values().filter(|k| !k.is_empty()).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::MemoryVault;

    fn provider(id: &str, url: &str) -> Provider {
        Provider {
            id: id.into(),
            name: id.into(),
            base_url: url.into(),
            kind: "llm".into(),
            preset: "custom".into(),
            models: vec![],
            legacy_all_chat: false,
            allow_key_over_http: false,
        }
    }

    #[test]
    fn https_everywhere_http_only_at_home() {
        assert_eq!(normalize_base_url(" https://api.x.com/v1/ ").unwrap(), "https://api.x.com/v1");
        for ok in [
            "http://127.0.0.1:1234/v1",
            "http://localhost:11434/v1",
            "http://[::1]:1234",
            "http://192.168.1.20:1234/v1",
            "http://10.0.0.5:11434/v1",
            "http://172.20.1.1:8000",
            "http://100.101.102.103:1234/v1",
            "http://laptop:1234/v1",
            "http://gaming-pc.local:1234/v1",
            "http://[fd12::1]:1234",
        ] {
            assert!(normalize_base_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://api.openai.com/v1",
            "http://8.8.8.8/v1",
            "http://172.32.0.1",
            "ftp://x.com",
            "https://x.com/v1?key=1",
            "https://user:pw@x.com",
            "not a url",
        ] {
            assert!(normalize_base_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn http_remote_is_only_plain_http_off_this_computer() {
        assert!(provider("a", "http://192.168.1.20:1234/v1").is_http_remote());
        assert!(!provider("a", "http://127.0.0.1:1234/v1").is_http_remote());
        assert!(!provider("a", "https://192.168.1.20/v1").is_http_remote());
    }

    #[test]
    fn ids_are_unique_slugs() {
        assert_eq!(slugify("My  Groq!"), "my-groq");
        assert_eq!(slugify("***"), "provider");
        let taken = vec!["groq".to_string(), "groq-2".to_string()];
        assert_eq!(unique_id("Groq", &taken), "groq-3");
    }

    #[test]
    fn vision_brings_chat_and_old_plain_lists_are_chat() {
        assert_eq!(normalize_services(&["vision".into()]), vec!["chat", "vision"]);
        assert_eq!(normalize_services(&["bogus".into()]), vec!["chat"]);
        let models = normalize_models(&json!(["a", {"id": "b", "services": ["images"]}, "a", 5]));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].services, vec!["chat"]);
        assert_eq!(models[1].services, vec!["images"]);
    }

    #[test]
    fn the_file_holds_no_keys_and_bad_entries_are_skipped() {
        let dir = std::env::temp_dir().join(format!("lmapi-test-{}", rand::random::<u64>()));
        let path = dir.join("providers.json");
        let good = provider("good", "https://api.x.com/v1");
        save_providers(&[good.clone()], &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("key\""), "{text}");
        std::fs::write(&path, json!({"version": 2, "providers": [
            {"id": "good", "name": "Good", "base_url": "https://api.x.com/v1"},
            {"id": "Bad Id", "name": "x", "base_url": "https://x.com"},
            {"id": "plain", "name": "x", "base_url": "http://api.x.com"},
            {"id": "good", "name": "Dup", "base_url": "https://y.com"}
        ]}).to_string()).unwrap();
        let loaded = load_providers(&path);
        assert_eq!(loaded.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["good"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_files_without_ticks_are_flagged_and_migrated_once() {
        let dir = std::env::temp_dir().join(format!("lmapi-test-{}", rand::random::<u64>()));
        let path = dir.join("providers.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, json!({"providers": [
            {"id": "ds", "name": "DeepSeek", "base_url": "https://api.deepseek.com/v1", "preset": "deepseek"}
        ]}).to_string()).unwrap();
        assert!(load_providers(&path)[0].legacy_all_chat);
        assert!(migrate_legacy_ticks(&path, "ds", &["deepseek-chat".into()]));
        let after = load_providers(&path);
        assert!(!after[0].legacy_all_chat);
        assert_eq!(after[0].models[0].id, "deepseek-chat");
        assert!(!migrate_legacy_ticks(&path, "ds", &["other".into()]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_store_reloads_when_the_file_changes() {
        let dir = std::env::temp_dir().join(format!("lmapi-test-{}", rand::random::<u64>()));
        let path = dir.join("providers.json");
        let vault: Arc<dyn Vault> = Arc::new(MemoryVault::with(&[("a", "sk-aaaaaaaaaaaa")]));
        save_providers(&[provider("a", "https://a.com")], &path).unwrap();
        let store = ProviderStore::new(vault, path.clone());
        assert_eq!(store.providers().len(), 1);
        assert_eq!(store.key("a"), "sk-aaaaaaaaaaaa");
        std::thread::sleep(std::time::Duration::from_millis(20));
        save_providers(&[provider("a", "https://a.com"), provider("b", "https://b.com")], &path).unwrap();
        assert_eq!(store.providers().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_hint_shows_the_last_four_only() {
        assert_eq!(key_hint("sk-1234567890abcd"), "••••abcd");
        assert_eq!(key_hint("short"), "••••");
        assert_eq!(key_hint(""), "");
    }
}
