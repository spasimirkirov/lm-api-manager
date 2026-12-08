//! The settings window (Tauri). Its commands are the only way the page reaches the providers;
//! a key goes in, but no command ever sends a saved key back to the page: only its last four
//! characters.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::Manager;
use tauri_plugin_opener::OpenerExt;

use crate::config::{
    key_hint, load_providers, providers_path, save_providers, unique_id, validate_provider, ModelEntry, Provider,
    MAX_KEY_CHARS,
};
use crate::presets::{CUSTOM, PRESETS};
use crate::upstream::{api_client, list_models, OfferedModel};
use crate::vault::Vault;

pub struct Settings {
    path: PathBuf,
    vault: Arc<dyn Vault>,
    client: reqwest::Client,
}

#[derive(Serialize)]
pub struct ProviderView {
    #[serde(flatten)]
    provider: Provider,
    has_key: bool,
    key_hint: String,
}

#[derive(Deserialize)]
pub struct ProviderDraft {
    id: Option<String>,
    name: String,
    preset: String,
    base_url: String,
    #[serde(default)]
    models: Vec<ModelEntry>,
    #[serde(default)]
    allow_key_over_http: bool,
}

/// What happens to the key: kept as saved, replaced by a new one, or removed.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum KeyChange {
    Keep,
    Replace { key: String },
    Remove,
}

fn clean_key(raw: &str) -> Result<String, String> {
    let key = raw.trim();
    if key.is_empty() {
        return Err("The key is empty".into());
    }
    if key.chars().count() > MAX_KEY_CHARS {
        return Err("The key is too long".into());
    }
    if key.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("The key contains spaces or line breaks: paste only the key".into());
    }
    Ok(key.to_string())
}

impl Settings {
    fn view(&self, provider: Provider) -> ProviderView {
        let key = self.vault.get(&provider.id).unwrap_or_default();
        ProviderView { has_key: !key.is_empty(), key_hint: key_hint(&key), provider }
    }

    fn provider_from(&self, draft: &ProviderDraft, existing: &[Provider]) -> Result<Provider, String> {
        let id = match draft.id.as_deref().filter(|id| existing.iter().any(|p| p.id == *id)) {
            Some(id) => id.to_string(),
            None => unique_id(&draft.name, &existing.iter().map(|p| p.id.clone()).collect::<Vec<_>>()),
        };
        let previous = existing.iter().find(|p| p.id == id);
        validate_provider(Provider {
            id,
            name: draft.name.clone(),
            base_url: draft.base_url.clone(),
            kind: "llm".into(),
            preset: draft.preset.clone(),
            models: draft.models.clone(),
            legacy_all_chat: draft.models.is_empty() && previous.is_some_and(|p| p.legacy_all_chat),
            allow_key_over_http: draft.allow_key_over_http,
        })
    }

    /// The key a draft would use: the new one, the saved one, or none.
    fn draft_key(&self, provider: &Provider, saved_id: Option<&str>, change: &KeyChange) -> Result<String, String> {
        let key = match change {
            KeyChange::Replace { key } => clean_key(key)?,
            KeyChange::Keep => saved_id.and_then(|id| self.vault.get(id)).unwrap_or_default(),
            KeyChange::Remove => String::new(),
        };
        if !key.is_empty() && provider.is_http_remote() && !provider.allow_key_over_http {
            return Err("This address uses plain http to another computer. Tick \"Send the key over my home network\", use https, or remove the key.".into());
        }
        if key.is_empty() && !provider.key_optional() {
            return Err(format!("{} needs an API key.", provider.name));
        }
        Ok(key)
    }
}

#[tauri::command]
fn catalog() -> Value {
    let presets: Vec<_> = PRESETS.iter().chain(std::iter::once(&CUSTOM)).collect();
    json!({ "presets": presets, "version": env!("CARGO_PKG_VERSION") })
}

#[tauri::command]
fn load(state: tauri::State<'_, Settings>) -> Value {
    let providers: Vec<ProviderView> = load_providers(&state.path).into_iter().map(|p| state.view(p)).collect();
    json!({ "providers": providers, "config_path": state.path.display().to_string() })
}

#[tauri::command]
fn save_provider(state: tauri::State<'_, Settings>, draft: ProviderDraft, key: KeyChange) -> Result<ProviderView, String> {
    let mut providers = load_providers(&state.path);
    let provider = state.provider_from(&draft, &providers)?;
    let saved_id = providers.iter().any(|p| p.id == provider.id).then(|| provider.id.clone());
    let new_key = state.draft_key(&provider, saved_id.as_deref(), &key)?;
    // The key first: the running server re-reads keys when the file changes.
    match key {
        KeyChange::Replace { .. } => state.vault.set(&provider.id, &new_key)?,
        KeyChange::Remove => state.vault.delete(&provider.id),
        KeyChange::Keep => {}
    }
    match providers.iter_mut().find(|p| p.id == provider.id) {
        Some(slot) => *slot = provider.clone(),
        None => providers.push(provider.clone()),
    }
    save_providers(&providers, &state.path).map_err(|e| format!("Could not save the provider list: {e}"))?;
    Ok(state.view(provider))
}

#[tauri::command]
fn delete_provider(state: tauri::State<'_, Settings>, id: String) -> Result<(), String> {
    let mut providers = load_providers(&state.path);
    providers.retain(|p| p.id != id);
    save_providers(&providers, &state.path).map_err(|e| format!("Could not save the provider list: {e}"))?;
    state.vault.delete(&id);
    Ok(())
}

/// What the provider offers, for the model table (also the connection test).
#[tauri::command]
async fn fetch_models(state: tauri::State<'_, Settings>, draft: ProviderDraft, key: KeyChange) -> Result<Vec<OfferedModel>, String> {
    let providers = load_providers(&state.path);
    let saved_id = draft.id.clone().filter(|id| providers.iter().any(|p| &p.id == id));
    let mut probe = state.provider_from(&draft, &providers)?;
    if let Some(id) = &saved_id {
        probe.id = id.clone();
    }
    let key = state.draft_key(&probe, saved_id.as_deref(), &key)?;
    list_models(&state.client, &probe, &key).await.map_err(|e| e.message)
}

/// Opens a provider's key or price page in the browser: https only.
#[tauri::command]
fn open_link(app: tauri::AppHandle, url: String) -> Result<(), String> {
    if !url.starts_with("https://") || url.contains(char::is_whitespace) {
        return Err("Only https links open".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

pub fn run(vault: Arc<dyn Vault>) {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .manage(Settings { path: providers_path(), vault, client: api_client() })
        .invoke_handler(tauri::generate_handler![catalog, load, save_provider, delete_provider, fetch_models, open_link])
        .run(tauri::generate_context!())
        .expect("LM API Manager could not open its window");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_keys_are_trimmed_and_checked() {
        assert_eq!(clean_key("  sk-abc123  \n").unwrap(), "sk-abc123");
        assert!(clean_key("").is_err());
        assert!(clean_key("sk-abc 123").is_err());
        assert!(clean_key(&"x".repeat(MAX_KEY_CHARS + 1)).is_err());
    }
}
