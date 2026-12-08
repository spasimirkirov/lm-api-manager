// The only way the page reaches the providers: the app's own commands (settings.rs).
// A saved key never comes back here, only its last four characters.
import { invoke } from '@tauri-apps/api/core';

export const catalog = () => invoke('catalog');
export const load = () => invoke('load');
export const saveProvider = (draft, key) => invoke('save_provider', { draft, key });
export const deleteProvider = (id) => invoke('delete_provider', { id });
export const fetchModels = (draft, key) => invoke('fetch_models', { draft, key });
export const openLink = (url) => invoke('open_link', { url });

export function errorText(error) {
  if (typeof error === 'string') return error;
  return error?.message || 'Something went wrong';
}
