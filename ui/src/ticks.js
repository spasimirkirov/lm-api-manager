// Which models are ticked and for what: the logic behind the model table, no React in it.
// `services` is an object { modelId: [service, ...] }. A model is ticked when at least one
// service is checked. Nothing is ever ticked on its own: the guessed services are applied only
// when the user clicks the model's name.

export const SERVICES = ['chat', 'vision', 'tts', 'images', 'stt'];
export const SERVICE_LABELS = { chat: 'Chat', vision: 'Vision', tts: 'Voice', images: 'Pictures', stt: 'Hearing' };

const IMAGE_HINTS = ['flux', 'sdxl', 'stable-diffusion', 'sd3', 'dall-e', 'gpt-image', 'imagen', '-image'];
const TTS_HINTS = ['tts', 'kokoro', 'eleven', 'orpheus', 'sonic', 'speech'];
// Speech recognition models (Hearing): checked before the voices, "whisper" names no voice.
const STT_HINTS = ['whisper', 'transcribe', 'parakeet', 'canary', 'stt'];
const VISION_HINTS = ['-vl', 'vision', 'gpt-4o', 'gemini', 'llava', 'pixtral', 'gemma3', 'qwen2.5vl', 'qwen3-vl'];

const ordered = (wanted) => SERVICES.filter((s) => wanted.has(s));

/**
 * What can be ticked for a provider. Vision goes through the chat endpoint (pictures in the
 * message), so any provider with chat may have a model that sees: providers add vision over
 * time (DeepSeek), and the user knows their model better than our list does.
 */
export function allowedServices(presetServices = SERVICES) {
  const allowed = new Set(presetServices);
  if (allowed.has('chat')) allowed.add('vision');
  return ordered(allowed);
}

export function guessServices(modelId, allowed = SERVICES) {
  const name = String(modelId || '').toLowerCase();
  let guess;
  if (IMAGE_HINTS.some((h) => name.includes(h))) guess = ['images'];
  else if (STT_HINTS.some((h) => name.includes(h))) guess = ['stt'];
  else if (TTS_HINTS.some((h) => name.includes(h))) guess = ['tts'];
  else if (VISION_HINTS.some((h) => name.includes(h))) guess = ['chat', 'vision'];
  else guess = ['chat'];
  const kept = guess.filter((s) => allowed.includes(s));
  if (kept.length) return kept;
  return allowed.includes('chat') ? ['chat'] : allowed.slice(0, 1);
}

/** Flip one service; vision comes with chat. Returns a new object (the same one if refused). */
export function toggleService(services, modelId, service, allowed = SERVICES) {
  if (!SERVICES.includes(service) || !allowed.includes(service)) return services;
  const wanted = new Set(services[modelId] || []);
  if (wanted.has(service)) {
    wanted.delete(service);
    if (service === 'chat') wanted.delete('vision');
  } else {
    wanted.add(service);
    if (service === 'vision') wanted.add('chat');
  }
  const next = { ...services };
  if (wanted.size) next[modelId] = ordered(wanted);
  else delete next[modelId];
  return next;
}

/** Tick a model with the services guessed from its name, or untick it entirely. */
export function toggleModel(services, modelId, allowed = SERVICES) {
  const next = { ...services };
  if (next[modelId]) delete next[modelId];
  else next[modelId] = guessServices(modelId, allowed);
  return next;
}

/** Offered plus ticked ids, sorted, through the filter box and the ticked-only switch. */
export function visibleModels(offered, services, needle = '', tickedOnly = false) {
  const query = needle.trim().toLowerCase();
  const names = [...new Set([...offered, ...Object.keys(services)])].sort((a, b) =>
    a.toLowerCase().localeCompare(b.toLowerCase()),
  );
  return names.filter((n) => n.toLowerCase().includes(query) && (!tickedOnly || services[n]));
}

export const tickedCount = (services) => Object.values(services).filter((v) => v?.length).length;

export function countText(services, offeredTotal = 0) {
  const ticked = tickedCount(services);
  if (!ticked) return 'Nothing ticked: Pal Engine gets no models from this provider';
  return offeredTotal ? `${ticked} of ${offeredTotal} ticked` : `${ticked} ticked`;
}

export const toServices = (models = []) => Object.fromEntries(models.map((m) => [m.id, [...m.services]]));

export const toModels = (services) =>
  Object.keys(services)
    .sort()
    .filter((id) => services[id]?.length)
    .map((id) => ({ id, services: services[id] }));
