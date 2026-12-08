import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import * as api from './api.js';
import {
  SERVICES,
  SERVICE_LABELS,
  allowedServices,
  countText,
  toModels,
  toServices,
  toggleModel,
  toggleService,
  visibleModels,
} from './ticks.js';
import { joinBaseUrl, splitBaseUrl } from './endpoint.js';

const CATEGORY_TITLES = {
  local: 'Local',
  cloud: 'Online services',
  custom: 'Anything else',
};
const CATEGORY_HINTS = {
  local: 'LM Studio or Ollama on this PC or on another computer in your home network. Pal Engine reaches every model through these connections.',
  cloud: 'Your own account with the service. You pay the service directly, Pal Engine never sees the key.',
  custom: 'Any server that speaks the OpenAI API.',
};

function isHttpRemote(url) {
  try {
    const parsed = new URL(url.trim());
    if (parsed.protocol !== 'http:') return false;
    const host = parsed.hostname.replace(/^\[|\]$/g, '').toLowerCase();
    return !(host === 'localhost' || host === '::1' || host.startsWith('127.'));
  } catch {
    return false;
  }
}

function Initial({ name }) {
  const letter = (name || '?').trim().charAt(0).toUpperCase() || '?';
  let hue = 0;
  for (const ch of name || '') hue = (hue * 31 + ch.charCodeAt(0)) % 360;
  return (
    <span className="initial" style={{ '--hue': hue }} aria-hidden="true">
      {letter}
    </span>
  );
}

function ServiceChips({ services }) {
  return (
    <span className="chips">
      {services.map((s) => (
        <span key={s} className={`chip chip-${s}`}>
          {SERVICE_LABELS[s]}
        </span>
      ))}
    </span>
  );
}

function ExternalLink({ url, children }) {
  if (!url) return null;
  return (
    <button type="button" className="link" onClick={() => api.openLink(url)}>
      {children} <span aria-hidden="true">↗</span>
    </button>
  );
}

function ConfirmModal({ confirm, onClose }) {
  if (!confirm) return null;
  return (
    <div className="modal-backdrop" role="presentation" onMouseDown={onClose}>
      <div className="modal" role="dialog" aria-modal="true" onMouseDown={(e) => e.stopPropagation()}>
        <h3>{confirm.title}</h3>
        <p>{confirm.text}</p>
        <div className="modal-actions">
          <button type="button" className="btn" onClick={onClose} autoFocus>
            Cancel
          </button>
          <button
            type="button"
            className={`btn ${confirm.danger ? 'btn-danger' : 'btn-primary'}`}
            onClick={() => {
              onClose();
              confirm.onConfirm();
            }}
          >
            {confirm.action}
          </button>
        </div>
      </div>
    </div>
  );
}

function Toast({ toast }) {
  if (!toast) return null;
  return (
    <div className={`toast toast-${toast.tone}`} role="status">
      {toast.text}
    </div>
  );
}

function Sidebar({ providers, presets, selected, onSelect, onAdd, version }) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="brand-title">LM API Manager</div>
        <div className="brand-sub">for Pal Engine · v{version}</div>
      </div>
      <button type="button" className="btn btn-primary btn-block" onClick={onAdd}>
        + Add provider
      </button>
      <nav className="provider-list" aria-label="Your providers">
        {providers.length === 0 && <p className="muted small">No providers yet.</p>}
        {providers.map((p) => {
          const preset = presets.find((x) => x.id === p.preset);
          const needsKey = !p.has_key && !preset?.key_optional;
          const ticked = p.models.length;
          return (
            <button
              type="button"
              key={p.id}
              className={`provider-item ${selected === p.id ? 'active' : ''}`}
              onClick={() => onSelect(p.id)}
            >
              <Initial name={p.name} />
              <span className="provider-text">
                <span className="provider-name">{p.name}</span>
                <span className={`provider-status ${needsKey || !ticked ? 'warn' : ''}`}>
                  {needsKey ? 'No key yet' : ticked ? `${ticked} model${ticked === 1 ? '' : 's'}` : 'No models ticked'}
                </span>
              </span>
            </button>
          );
        })}
      </nav>
      <div className="sidebar-foot small muted">
        <span className="lock" aria-hidden="true">🔒</span> Keys are encrypted by Windows in the Credential Manager. Pal
        Engine never sees them.
      </div>
    </aside>
  );
}

function Catalog({ presets, onPick }) {
  const groups = ['local', 'cloud', 'custom'];
  return (
    <div className="page">
      <header className="page-head">
        <h1>Add a provider</h1>
        <p className="muted">
          Pick where the models come from. You can add as many as you like and choose which models Pal Engine may use.
        </p>
      </header>
      {groups.map((group) => (
        <section key={group} className="catalog-group">
          <h2>{CATEGORY_TITLES[group]}</h2>
          <p className="muted small">{CATEGORY_HINTS[group]}</p>
          <div className="cards">
            {presets
              .filter((p) => p.category === group)
              .map((p) => (
                <article key={p.id} className="card">
                  <div className="card-head">
                    <Initial name={p.name} />
                    <h3>{p.name}</h3>
                    <span className="card-links">
                      <ExternalLink url={p.key_url}>Key</ExternalLink>
                      <ExternalLink url={p.pricing_url}>Prices</ExternalLink>
                    </span>
                  </div>
                  <p className="card-text">{p.description}</p>
                  <div className="card-foot">
                    <ServiceChips services={p.services} />
                    <button type="button" className="btn btn-primary btn-sm" onClick={() => onPick(p.id)}>
                      Add
                    </button>
                  </div>
                </article>
              ))}
          </div>
        </section>
      ))}
    </div>
  );
}

function KeyField({ preset, saved, keyState, setKeyState }) {
  const [show, setShow] = useState(false);
  const optional = preset.key_optional;
  if (saved.has_key && keyState.action === 'keep') {
    return (
      <div className="key-saved">
        <span className="key-hint">
          <span aria-hidden="true">🔒</span> Saved key <code>{saved.key_hint}</code>
        </span>
        <button type="button" className="btn btn-sm" onClick={() => setKeyState({ action: 'replace', key: '' })}>
          Replace
        </button>
        <button type="button" className="btn btn-sm btn-ghost-danger" onClick={() => setKeyState({ action: 'remove' })}>
          Remove
        </button>
      </div>
    );
  }
  if (keyState.action === 'remove') {
    return (
      <div className="key-saved">
        <span className="muted">The key is removed when you save.</span>
        <button type="button" className="btn btn-sm" onClick={() => setKeyState({ action: 'keep' })}>
          Undo
        </button>
      </div>
    );
  }
  return (
    <div className="key-input">
      <div className="input-with-button">
        <input
          type={show ? 'text' : 'password'}
          value={keyState.key || ''}
          placeholder={optional ? 'Only if your server asks for one' : 'Paste your API key'}
          autoComplete="off"
          spellCheck={false}
          onChange={(e) => setKeyState({ action: 'replace', key: e.target.value })}
        />
        <button type="button" className="btn btn-sm" onClick={() => setShow(!show)} aria-pressed={show}>
          {show ? 'Hide' : 'Show'}
        </button>
      </div>
      {saved.has_key && (
        <button type="button" className="link small" onClick={() => setKeyState({ action: 'keep' })}>
          Keep the saved key
        </button>
      )}
    </div>
  );
}

function ModelTable({ preset, offered, free, services, setServices }) {
  const [filter, setFilter] = useState('');
  const [tickedOnly, setTickedOnly] = useState(false);
  const rows = useMemo(() => visibleModels(offered, services, filter, tickedOnly), [offered, services, filter, tickedOnly]);
  const allowed = useMemo(() => allowedServices(preset.services), [preset.services]);
  return (
    <div className="models">
      <div className="models-toolbar">
        <input
          type="search"
          placeholder="Filter models"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          aria-label="Filter models"
        />
        <label className="switch">
          <input type="checkbox" checked={tickedOnly} onChange={(e) => setTickedOnly(e.target.checked)} />
          <span>Ticked only</span>
        </label>
        <span className={`models-count ${Object.keys(services).length ? '' : 'warn'}`}>
          {countText(services, offered.length)}
        </span>
      </div>
      <div className="table-wrap">
        <table>
          <thead>
            <tr>
              <th>Model</th>
              {SERVICES.map((s) => (
                <th key={s} className="cell-center">
                  {SERVICE_LABELS[s]}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && (
              <tr>
                <td colSpan={5} className="muted empty-row">
                  {offered.length ? 'No model matches the filter.' : 'Load the models to tick the ones Pal Engine may use.'}
                </td>
              </tr>
            )}
            {rows.map((id) => {
              const ticked = Boolean(services[id]);
              return (
                <tr key={id} className={ticked ? 'ticked' : ''}>
                  <td>
                    <button
                      type="button"
                      className="model-name"
                      title={ticked ? 'Untick this model' : 'Tick with the usual services for this model'}
                      onClick={() => setServices(toggleModel(services, id, allowed))}
                    >
                      {id}
                    </button>
                    {free.has(id) && <span className="badge-free">free</span>}
                    {!offered.includes(id) && offered.length > 0 && (
                      <span className="badge-gone" title="The provider did not list this model">not listed</span>
                    )}
                  </td>
                  {SERVICES.map((s) => (
                    <td key={s} className="cell-center">
                      {allowed.includes(s) ? (
                        <input
                          type="checkbox"
                          aria-label={`${id}: ${SERVICE_LABELS[s]}`}
                          checked={Boolean(services[id]?.includes(s))}
                          onChange={() => setServices(toggleService(services, id, s, allowed))}
                        />
                      ) : (
                        <span className="muted" title={`${preset.name} does not offer this`}>
                          –
                        </span>
                      )}
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </div>
  );
}

const EMPTY_SAVED = { has_key: false, key_hint: '', models: [] };

function Editor({ preset, saved, onSaved, onDelete, onDirty, notify }) {
  const isNew = !saved.id;
  const [name, setName] = useState(saved.name || preset.name);
  const [endpoint, setEndpoint] = useState(() => splitBaseUrl(saved.base_url || preset.base_url));
  const [editAddress, setEditAddress] = useState(preset.category !== 'cloud');
  const joined = joinBaseUrl(endpoint);
  const baseUrl = joined.ok ? joined.url : '';
  const setPart = (part) => (e) => setEndpoint((current) => ({ ...current, [part]: e.target.value }));
  const [keyState, setKeyState] = useState({ action: saved.has_key ? 'keep' : 'replace', key: '' });
  const [allowHttpKey, setAllowHttpKey] = useState(Boolean(saved.allow_key_over_http));
  const [services, setServices] = useState(() => toServices(saved.models));
  const [offered, setOffered] = useState([]);
  const [free, setFree] = useState(() => new Set());
  const [loading, setLoading] = useState(false);
  const [loadResult, setLoadResult] = useState(null);
  const [saving, setSaving] = useState(false);

  const initial = useRef(
    JSON.stringify([saved.name || preset.name, saved.base_url || preset.base_url, toModels(toServices(saved.models)), Boolean(saved.allow_key_over_http)]),
  );
  const dirty =
    isNew ||
    keyState.action === 'remove' ||
    (keyState.action === 'replace' && Boolean(keyState.key?.trim())) ||
    JSON.stringify([name, baseUrl, toModels(services), allowHttpKey]) !== initial.current;
  useEffect(() => onDirty(dirty), [dirty, onDirty]);

  const httpRemote = isHttpRemote(baseUrl);
  const keyGiven = keyState.action === 'keep' ? saved.has_key : keyState.action === 'replace' && Boolean(keyState.key?.trim());

  const draft = () => ({
    id: saved.id || null,
    name,
    preset: preset.id,
    base_url: baseUrl,
    models: toModels(services),
    allow_key_over_http: allowHttpKey,
  });
  const keyChange = () =>
    keyState.action === 'replace' && keyState.key?.trim()
      ? { action: 'replace', key: keyState.key }
      : keyState.action === 'remove'
        ? { action: 'remove' }
        : { action: 'keep' };

  const loadModels = useCallback(async () => {
    setLoading(true);
    setLoadResult(null);
    try {
      const list = await api.fetchModels(draft(), keyChange());
      setOffered(list.map((m) => m.id));
      setFree(new Set(list.filter((m) => m.free).map((m) => m.id)));
      setLoadResult({ ok: true, text: `Connected: ${list.length} model${list.length === 1 ? '' : 's'} offered.` });
    } catch (error) {
      setLoadResult({ ok: false, text: api.errorText(error) });
    } finally {
      setLoading(false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [name, baseUrl, keyState, allowHttpKey, services]);

  useEffect(() => {
    if (!isNew && (saved.has_key || preset.key_optional)) loadModels();
    // Once, when an existing provider is opened.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function save() {
    setSaving(true);
    try {
      const view = await api.saveProvider(draft(), keyChange());
      onSaved(view);
      notify(`${view.name} saved. Pal Engine uses it on its next request.`, 'ok');
    } catch (error) {
      notify(api.errorText(error), 'bad');
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="page editor">
      <header className="page-head editor-head">
        <Initial name={name} />
        <div className="editor-title">
          <input className="title-input" value={name} onChange={(e) => setName(e.target.value)} aria-label="Name" />
          <span className="muted small">
            {preset.name}
            {saved.id && (
              <>
                {' '}
                · models in Pal Engine start with <code>{saved.id}/</code>
              </>
            )}
          </span>
        </div>
        <span className="head-links">
          <ExternalLink url={preset.key_url}>Get a key</ExternalLink>
          <ExternalLink url={preset.pricing_url}>Prices</ExternalLink>
        </span>
        <span className="head-actions">
          {dirty && !isNew && <span className="muted small">Unsaved changes</span>}
          {!isNew && (
            <button type="button" className="btn btn-ghost-danger" onClick={() => onDelete(saved)}>
              Delete
            </button>
          )}
          <button type="button" className="btn btn-primary" onClick={save} disabled={saving || !dirty}>
            {saving ? 'Saving…' : isNew ? 'Add provider' : 'Save'}
          </button>
        </span>
      </header>

      <section className="panel">
        <h2>Connection</h2>
        <div className="field">
          <label htmlFor="conn-name">Name</label>
          <input id="conn-name" value={name} onChange={(e) => setName(e.target.value)} placeholder={preset.name} />
          <p className="hint">How this connection is called in Pal Engine's model lists.</p>
        </div>
        <div className="field">
          <label htmlFor="address">Address</label>
          {editAddress ? (
            <div className="address-row">
              <input
                id="address"
                value={endpoint.address}
                placeholder={splitBaseUrl(preset.address_hint).address || 'https://'}
                spellCheck={false}
                onChange={setPart('address')}
              />
              <span className="address-sep">:</span>
              <input
                className="port"
                aria-label="Port"
                inputMode="numeric"
                value={endpoint.port}
                placeholder={splitBaseUrl(preset.address_hint).port || 'port'}
                onChange={setPart('port')}
              />
              <input
                className="path"
                aria-label="Path"
                value={endpoint.path}
                placeholder="/v1"
                spellCheck={false}
                onChange={setPart('path')}
              />
            </div>
          ) : (
            <div className="readonly-row">
              <code>{baseUrl}</code>
              <button type="button" className="link small" onClick={() => setEditAddress(true)}>
                Change
              </button>
            </div>
          )}
          {editAddress && !joined.ok && (
            <p className="hint bad-text">{joined.error === 'port' ? 'The port is a number from 1 to 65535.' : 'Type the address of the server.'}</p>
          )}
          {editAddress && joined.ok && <p className="hint">Pal Engine's requests go to <code>{baseUrl}</code></p>}
          {(preset.category === 'local' || preset.category === 'legacy') && (
            <p className="hint">
              On another computer in your home network? Type its address (Windows Settings › Network on that
              computer) and the server's port.
            </p>
          )}
        </div>
        <div className="field">
          <label>
            API key {preset.key_optional && <span className="muted">(optional)</span>}
          </label>
          <KeyField preset={preset} saved={saved} keyState={keyState} setKeyState={setKeyState} />
        </div>
        {httpRemote && (
          <div className={`notice ${keyGiven && !allowHttpKey ? 'notice-warn' : ''}`}>
            <p>
              This address uses plain <code>http://</code>: what you send crosses your home network unencrypted.
              That is fine for a server without a key. A key is sent only if you allow it here.
            </p>
            <label className="switch">
              <input type="checkbox" checked={allowHttpKey} onChange={(e) => setAllowHttpKey(e.target.checked)} />
              <span>Send the key over my home network</span>
            </label>
          </div>
        )}
        <div className="row">
          <button type="button" className="btn" onClick={loadModels} disabled={loading}>
            {loading ? 'Connecting…' : offered.length ? 'Reload models' : 'Test and load models'}
          </button>
          {loadResult && <span className={loadResult.ok ? 'ok-text' : 'bad-text'}>{loadResult.text}</span>}
        </div>
      </section>

      <section className="panel panel-grow">
        <h2>Models Pal Engine may use</h2>
        <p className="muted small">
          Tick a service per model. Click a model's name to tick it with the usual services. Only ticked models are
          shown in Pal Engine.
        </p>
        <ModelTable preset={preset} offered={offered} free={free} services={services} setServices={setServices} />
      </section>
    </div>
  );
}

export default function App() {
  const [presets, setPresets] = useState([]);
  const [version, setVersion] = useState('');
  const [providers, setProviders] = useState([]);
  const [view, setView] = useState(null); // { kind: 'catalog' } | { kind: 'provider', id } | { kind: 'new', preset }
  const [toast, setToast] = useState(null);
  const [confirm, setConfirm] = useState(null);
  const [fatal, setFatal] = useState('');
  const dirty = useRef(false);
  const onDirty = useCallback((value) => {
    dirty.current = value;
  }, []);

  const notify = useCallback((text, tone = 'ok') => {
    setToast({ text, tone, at: Date.now() });
  }, []);
  useEffect(() => {
    if (!toast) return undefined;
    const timer = setTimeout(() => setToast(null), toast.tone === 'bad' ? 6000 : 3500);
    return () => clearTimeout(timer);
  }, [toast]);

  useEffect(() => {
    Promise.all([api.catalog(), api.load()])
      .then(([cat, data]) => {
        setPresets(cat.presets);
        setVersion(cat.version);
        setProviders(data.providers);
        setView(data.providers.length ? { kind: 'provider', id: data.providers[0].id } : { kind: 'catalog' });
      })
      .catch((error) => setFatal(api.errorText(error)));
  }, []);

  const go = (next) => {
    if (!dirty.current) {
      setView(next);
      return;
    }
    setConfirm({
      title: 'Leave without saving?',
      text: 'Your changes to this provider are not saved yet.',
      action: 'Leave',
      danger: true,
      onConfirm: () => {
        dirty.current = false;
        setView(next);
      },
    });
  };

  const current = view?.kind === 'provider' ? providers.find((p) => p.id === view.id) : null;
  const preset =
    view?.kind === 'new'
      ? presets.find((p) => p.id === view.preset)
      : current
        ? presets.find((p) => p.id === current.preset) || presets.find((p) => p.id === 'custom')
        : null;

  function onSaved(saved) {
    setProviders((list) => {
      const exists = list.some((p) => p.id === saved.id);
      return exists ? list.map((p) => (p.id === saved.id ? saved : p)) : [...list, saved];
    });
    dirty.current = false;
    setView({ kind: 'provider', id: saved.id, saved: Date.now() });
  }

  function onDelete(provider) {
    setConfirm({
      title: `Delete ${provider.name}?`,
      text: 'Its key is removed from the Credential Manager and Pal Engine can no longer use its models.',
      action: 'Delete',
      danger: true,
      onConfirm: async () => {
        try {
          await api.deleteProvider(provider.id);
          const rest = providers.filter((p) => p.id !== provider.id);
          setProviders(rest);
          dirty.current = false;
          setView(rest.length ? { kind: 'provider', id: rest[0].id } : { kind: 'catalog' });
          notify(`${provider.name} deleted.`);
        } catch (error) {
          notify(api.errorText(error), 'bad');
        }
      },
    });
  }

  if (fatal) return <div className="fatal">LM API Manager could not start: {fatal}</div>;
  if (!view) return <div className="fatal muted">Loading…</div>;

  return (
    <div className="layout">
      <Sidebar
        providers={providers}
        presets={presets}
        version={version}
        selected={view.kind === 'provider' ? view.id : null}
        onSelect={(id) => go({ kind: 'provider', id })}
        onAdd={() => go({ kind: 'catalog' })}
      />
      <main className="main">
        {view.kind === 'catalog' && <Catalog presets={presets} onPick={(id) => go({ kind: 'new', preset: id })} />}
        {preset && (view.kind === 'new' || current) && (
          <Editor
            key={view.kind === 'new' ? `new-${view.preset}` : `${current.id}-${view.saved || 0}`}
            preset={preset}
            saved={current || EMPTY_SAVED}
            onSaved={onSaved}
            onDelete={onDelete}
            onDirty={onDirty}
            notify={notify}
          />
        )}
      </main>
      <ConfirmModal confirm={confirm} onClose={() => setConfirm(null)} />
      <Toast toast={toast} />
    </div>
  );
}
