// The connection address as the window shows it (address, port, path) and as it is saved
// (one base URL). No React here: tested in endpoint.test.js.

/** "http://192.168.1.20:1234/v1" -> { address: "http://192.168.1.20", port: "1234", path: "/v1" }. */
export function splitBaseUrl(url) {
  const text = String(url || '').trim();
  if (!text) return { address: '', port: '', path: '' };
  try {
    const parsed = new URL(text);
    return {
      address: `${parsed.protocol}//${parsed.hostname.includes(':') ? `[${parsed.hostname.replace(/^\[|\]$/g, '')}]` : parsed.hostname}`,
      port: parsed.port,
      path: parsed.pathname === '/' ? '' : parsed.pathname.replace(/\/+$/, ''),
    };
  } catch {
    return { address: text, port: '', path: '' };
  }
}

/**
 * { address, port, path } -> { ok, url } or { ok: false, error: 'address' | 'port' }.
 * An address without a scheme gets http:// for this computer and the home network, else https://.
 */
export function joinBaseUrl({ address, port, path }) {
  let host = String(address || '').trim().replace(/\/+$/, '');
  if (!host) return { ok: false, error: 'address' };
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(host)) {
    const name = host.split(/[:/]/)[0].toLowerCase();
    const home = name === 'localhost' || /^(127|10|192\.168|169\.254)\./.test(name) || !name.includes('.') || name.endsWith('.local');
    host = `${home ? 'http' : 'https'}://${host}`;
  }
  const portText = String(port || '').trim();
  if (portText && !(/^\d{1,5}$/.test(portText) && Number(portText) >= 1 && Number(portText) <= 65535)) {
    return { ok: false, error: 'port' };
  }
  let parsed;
  try {
    parsed = new URL(host);
  } catch {
    return { ok: false, error: 'address' };
  }
  if (!['http:', 'https:'].includes(parsed.protocol) || !parsed.hostname) return { ok: false, error: 'address' };
  if (portText) parsed.port = portText;
  const cleanPath = String(path || '').trim().replace(/^\/*/, '/').replace(/\/+$/, '');
  const base = `${parsed.protocol}//${parsed.host}${parsed.pathname.replace(/\/+$/, '')}`;
  return { ok: true, url: `${base}${cleanPath === '/' ? '' : cleanPath}` };
}
