//! Known providers for the catalog: they fill the base URL. "Custom" leaves it empty.
//! What each one offers is what its own docs confirm (README, Sources).

use serde::Serialize;

pub const ALL_SERVICES: &[&str] = &["chat", "vision", "tts", "images", "stt"];
const CHAT_VISION: &[&str] = &["chat", "vision"];
const OPENAI_VOICES: &[&str] = &[
    "alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer", "verse", "marin", "cedar",
];

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    /// "local" (LM Studio / Ollama, here or in the home network), "cloud" (an account with a key),
    /// "custom"; "legacy" presets are not in the catalog, only kept for saved connections.
    pub category: &'static str,
    /// Extra request headers some OpenAI-compatible endpoints want (never the key itself).
    #[serde(skip)]
    pub headers: &'static [(&'static str, &'static str)],
    /// Header the key goes in besides "Authorization: Bearer" (Anthropic reads x-api-key).
    #[serde(skip)]
    pub key_header: &'static str,
    pub services: &'static [&'static str],
    /// "" = OpenAI-compatible; "elevenlabs" = the small TTS adapter.
    #[serde(skip)]
    pub adapter: &'static str,
    /// How image requests are shaped: "openai" (size, response_format) or "together" (width/height).
    #[serde(skip)]
    pub images_style: &'static str,
    /// Fixed voice lists where the docs give them (the provider has no voice-list endpoint).
    #[serde(skip)]
    pub voices: &'static [&'static str],
    /// A server of your own may run without a key.
    pub key_optional: bool,
    /// The address field's example, for presets where the user types the address.
    pub address_hint: &'static str,
    pub description: &'static str,
    pub key_url: &'static str,
    pub pricing_url: &'static str,
}

const BASE: Preset = Preset {
    id: "",
    name: "",
    base_url: "",
    category: "cloud",
    headers: &[],
    key_header: "",
    services: CHAT_VISION,
    adapter: "",
    images_style: "openai",
    voices: &[],
    key_optional: false,
    address_hint: "",
    description: "",
    key_url: "",
    pricing_url: "",
};

pub const CUSTOM: Preset = Preset {
    id: "custom",
    name: "Custom (OpenAI-compatible)",
    category: "custom",
    services: ALL_SERVICES,
    key_optional: true,
    address_hint: "https://example.com/v1",
    description: "Any server that speaks the OpenAI API: vLLM, llama.cpp server, LocalAI, a company gateway.",
    ..BASE
};

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "openai",
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        services: ALL_SERVICES,
        voices: OPENAI_VOICES,
        description: "The original GPT models: strong chat and vision, GPT Image pictures and natural voices.",
        key_url: "https://platform.openai.com/api-keys",
        pricing_url: "https://openai.com/api/pricing/",
        ..BASE
    },
    Preset {
        id: "deepseek",
        name: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        services: &["chat"],
        description: "Very cheap, strong chat and reasoning models. Tick Vision for a model that sees pictures.",
        key_url: "https://platform.deepseek.com/api_keys",
        pricing_url: "https://api-docs.deepseek.com/quick_start/pricing",
        ..BASE
    },
    Preset {
        id: "openrouter",
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        description: "One key for hundreds of models from many labs, including free ones. Chat and vision.",
        key_url: "https://openrouter.ai/keys",
        pricing_url: "https://openrouter.ai/models",
        ..BASE
    },
    Preset {
        id: "groq",
        name: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        services: &["chat", "vision", "tts", "stt"],
        voices: &["troy", "hannah", "austin"],
        description: "Very fast open models on custom chips, plus Orpheus voices and Whisper speech recognition.",
        key_url: "https://console.groq.com/keys",
        pricing_url: "https://groq.com/pricing",
        ..BASE
    },
    Preset {
        id: "mistral",
        name: "Mistral",
        base_url: "https://api.mistral.ai/v1",
        description: "European models: Mistral Large, Pixtral for vision, a free tier for testing.",
        key_url: "https://console.mistral.ai/api-keys",
        pricing_url: "https://mistral.ai/pricing",
        ..BASE
    },
    Preset {
        id: "ollama",
        name: "Ollama Cloud",
        base_url: "https://ollama.com/v1",
        description: "Big open models hosted by Ollama, the same names you use locally. Chat and vision.",
        key_url: "https://ollama.com/settings/keys",
        pricing_url: "https://ollama.com/pricing",
        ..BASE
    },
    Preset {
        id: "gemini",
        name: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        services: &["chat", "vision", "images"],
        description: "Google Gemini: long context, vision and image generation, with a free tier.",
        key_url: "https://aistudio.google.com/apikey",
        pricing_url: "https://ai.google.dev/gemini-api/docs/pricing",
        ..BASE
    },
    Preset {
        id: "anthropic",
        name: "Anthropic",
        base_url: "https://api.anthropic.com/v1",
        headers: &[("anthropic-version", "2023-06-01")],
        key_header: "x-api-key",
        description: "Claude models: careful chat and strong vision. Chat and vision only.",
        key_url: "https://console.anthropic.com/settings/keys",
        pricing_url: "https://www.anthropic.com/pricing#api",
        ..BASE
    },
    Preset {
        id: "deepinfra",
        name: "DeepInfra",
        base_url: "https://api.deepinfra.com/v1/openai",
        services: ALL_SERVICES,
        description: "Cheap open models: DeepSeek, Llama, FLUX images, Kokoro voices.",
        key_url: "https://deepinfra.com/dash/api_keys",
        pricing_url: "https://deepinfra.com/pricing",
        ..BASE
    },
    Preset {
        id: "together",
        name: "Together AI",
        base_url: "https://api.together.ai/v1",
        services: ALL_SERVICES,
        images_style: "together",
        voices: &["tara", "af_alloy", "friendly sidekick"],
        description: "Open models at low prices: Llama, Qwen, FLUX images and Kokoro / Orpheus voices.",
        key_url: "https://api.together.ai/settings/api-keys",
        pricing_url: "https://www.together.ai/pricing",
        ..BASE
    },
    Preset {
        id: "fireworks",
        name: "Fireworks AI",
        base_url: "https://api.fireworks.ai/inference/v1",
        description: "Fast open chat and vision models (Llama, Qwen, DeepSeek).",
        key_url: "https://app.fireworks.ai/settings/users/api-keys",
        pricing_url: "https://fireworks.ai/pricing",
        ..BASE
    },
    Preset {
        id: "elevenlabs",
        name: "ElevenLabs",
        base_url: "https://api.elevenlabs.io",
        services: &["tts"],
        adapter: "elevenlabs",
        description: "The most natural voices, many languages, your own cloned voices. Speech only.",
        key_url: "https://elevenlabs.io/app/settings/api-keys",
        pricing_url: "https://elevenlabs.io/pricing/api",
        ..BASE
    },
    Preset {
        id: "lmstudio-local",
        name: "LM Studio",
        base_url: "http://localhost:1234/v1",
        category: "local",
        address_hint: "http://localhost:1234/v1",
        key_optional: true,
        description: "On this PC (Developer › Start Server), or on another computer in your home network (Serve on Local Network there): change the address. A key only if you turned on Require Authentication.",
        ..BASE
    },
    Preset {
        id: "ollama-local",
        name: "Ollama (Local)",
        base_url: "http://localhost:11434/v1",
        category: "local",
        address_hint: "http://localhost:11434/v1",
        key_optional: true,
        description: "On this PC, or on another computer in your home network (OLLAMA_HOST=0.0.0.0 there): change the address. No key needed.",
        ..BASE
    },
    // The two below are not in the catalog any more ("legacy"): LM Studio and Ollama (Local)
    // take any address. They stay so connections saved with them (0.3.x) still open.
    Preset {
        id: "lmstudio-network",
        name: "LM Studio on another computer",
        category: "legacy",
        address_hint: "http://192.168.1.20:1234/v1",
        key_optional: true,
        description: "LM Studio running on a laptop or a second PC in your home network (Developer › Serve on Local Network).",
        ..BASE
    },
    Preset {
        id: "ollama-network",
        name: "Ollama on another computer",
        category: "legacy",
        address_hint: "http://192.168.1.20:11434/v1",
        key_optional: true,
        description: "Ollama running on a laptop or a second PC in your home network (OLLAMA_HOST=0.0.0.0 on that computer).",
        ..BASE
    },
    Preset {
        id: "tts-server",
        name: "My speech server",
        category: "custom",
        services: &["tts", "stt"],
        address_hint: "http://192.168.1.20:8880/v1",
        key_optional: true,
        description: "Your own OpenAI-compatible speech server, for voices (Kokoro-FastAPI, openedai-speech) or speech recognition (speaches, faster-whisper-server, LocalAI), here or on another computer.",
        ..BASE
    },
];

pub fn preset_for(id: &str) -> Option<&'static Preset> {
    if id == CUSTOM.id {
        return Some(&CUSTOM);
    }
    PRESETS.iter().find(|p| p.id == id)
}

/// Services a preset's docs confirm; a custom endpoint may offer any of them.
pub fn preset_services(id: &str) -> &'static [&'static str] {
    preset_for(id).map(|p| p.services).unwrap_or(ALL_SERVICES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_has_a_unique_id_and_valid_services() {
        let mut seen = std::collections::HashSet::new();
        for preset in PRESETS.iter().chain(std::iter::once(&CUSTOM)) {
            assert!(seen.insert(preset.id), "duplicate {}", preset.id);
            assert!(!preset.services.is_empty());
            assert!(preset.services.iter().all(|s| ALL_SERVICES.contains(s)));
            if preset.category == "cloud" {
                assert!(preset.base_url.starts_with("https://"), "{}", preset.id);
                assert!(!preset.key_optional);
            }
        }
    }

    #[test]
    fn the_local_section_is_lm_studio_and_ollama() {
        let local: Vec<_> = PRESETS.iter().filter(|p| p.category == "local").map(|p| p.name).collect();
        assert_eq!(local, ["LM Studio", "Ollama (Local)"]);
        // Connections saved with the old "on another computer" presets still find theirs.
        assert!(preset_for("lmstudio-network").is_some() && preset_for("ollama-network").is_some());
    }

    #[test]
    fn anthropic_sends_its_headers() {
        let preset = preset_for("anthropic").unwrap();
        assert_eq!(preset.key_header, "x-api-key");
        assert_eq!(preset.headers, &[("anthropic-version", "2023-06-01")]);
    }
}
