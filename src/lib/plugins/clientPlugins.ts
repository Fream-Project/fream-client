/**
 * Client parts of server plugins, phase 9a: which plugins run in this client, the user's consent per version,
 * the local cache, works offline and where their files are served, `fream-plugin` scheme, see src-tauri plugins
 */
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getVersion } from '@tauri-apps/api/app';
import { get, writable } from 'svelte/store';
import { getActiveServer, getAuthToken } from '#lib/api.ts';

export type PluginLevel = 'sandbox' | 'theme' | 'ui' | 'native';
export type PluginSlotName = 'page' | 'gamePanel' | 'settings' | 'overlay' | 'background';

/**
 * Client part of a plugin
 */
export interface ClientPart {
    level: PluginLevel;
    title: Record<string, string>;
    pages: Partial<Record<PluginSlotName, string>>;
    theme: string | null;
    /**
     * ES module of a ui plugin (exports activate(fream))
     */
    script?: string | null;
    /**
     * Level native: program per platform, e.g. linux-x86_64 and its checksum from the server
     */
    native?: Record<string, string>;
    nativeSha256?: Record<string, string>;
    network: string[];
    zip: string;
    /**
     * Largest client part in bytes, the setting plugin_client_max_mb of the server
     */
    maxBytes: number;
}

/**
 * Plugin as the server lists it
 */
export interface ServerPlugin {
    id: string;
    name: string;
    version: string;
    versionKey: string;
    requiredClient: string;
    clientRequired: boolean;
    permissions: { key: string; name: string; description: string }[];
    client?: ClientPart;
}

/**
 * Plugin with a cached client part
 */
export interface ActivePlugin extends ServerPlugin {
    client: ClientPart;
    /**
     * Path of its files below the scheme root, `<server>/<id>/<version key>`.
     */
    base: string;
}

/**
 * Answer of the user to a version
 */
interface Consent {
    versionKey: string;
    accepted: boolean;
}

/**
 * Cached version from the backend
 */
interface CachedPlugin {
    id: string;
    versionKey: string;
    base: string;
}

/**
 * Plugins running in this client
 */
export const activePlugins = writable<ActivePlugin[]>([]);
/**
 * Plugins, with a client part the user still has to answer for their current version
 */
export const pendingConsents = writable<ServerPlugin[]>([]);
/**
 * All plugins with a client part the server offers this user, for the settings list
 */
export const offeredPlugins = writable<ServerPlugin[]>([]);
/**
 * The user's answers: plugin id -> consent
 */
export const consents = writable<Record<string, Consent>>({});
/**
 * Running downloads: plugin id -> progress
 */
export const pluginDownloads = writable<Record<string, { name: string; received: number; total: number }>>({});
/**
 * Plugins this client cannot run, too old client, failed download
 */
export const pluginProblems = writable<Record<string, string>>({});

const isWindows = typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent);

/**
 * URL of a file of a cached plugin version
 */
export function pluginFileUrl(base: string, file: string): string {
    const path = `${base}/${file.split('/').map(encodeURIComponent).join('/')}`;
    return isWindows ? `http://fream-plugin.localhost/${path}` : `fream-plugin://localhost/${path}`;
}

/**
 * Title in the user's language, English, then the plugin's name as fallback
 */
export function pluginTitle(p: ServerPlugin, lang: string | null | undefined): string {
    const titles = p.client?.title ?? {};
    const short = (lang ?? 'en').split('-')[0];
    return titles[short] ?? titles.en ?? p.name ?? p.id;
}


/**
 * Helper Method: Version parts
 * @param v: string version text
 * @return [number, number, number, string] | null Major, minor, patch, suffix, null if invalid
 */
function parseVersion(v: string): [number, number, number, string] | null {
    const m = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/.exec(v.trim());
    return m ? [Number(m[1]), Number(m[2]), Number(m[3]), m[4] ?? ''] : null;
}

/**
 * Helper Method: Compares two versions
 * @param a: [number, number, number, string] first
 * @param b: [number, number, number, string] second
 * @return number Negative, 0 or positive
 */
function compareVersions(a: [number, number, number, string], b: [number, number, number, string]): number {
    for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return (a[i] as number) - (b[i] as number);
    if (a[3] === b[3]) return 0;
    if (a[3] === '') return 1;
    if (b[3] === '') return -1;
    return a[3] < b[3] ? -1 : 1;
}

/**
 * `">=0.7.0 <1.0.0"`, empty / `*` = any. Unreadable ranges never match
 */
export function versionMatches(range: string | null | undefined, version: string): boolean {
    const r = (range ?? '').trim();
    if (r === '' || r === '*') return true;
    const v = parseVersion(version);
    if (!v) return false;
    const parts = r.match(/(>=|<=|>|<|=)?\s*[^\s<>=]+/g);
    if (!parts) return false;
    return parts.every((part) => {
        const m = /^(>=|<=|>|<|=)?\s*(\S+)$/.exec(part.trim());
        const target = m ? parseVersion(m[2]) : null;
        if (!m || !target) return false;
        const c = compareVersions(v, target);
        switch (m[1]) {
            case '>=': return c >= 0;
            case '>': return c > 0;
            case '<=': return c <= 0;
            case '<': return c < 0;
            default: return c === 0;
        }
    });
}


/**
 * Helper Method: Storage key of a server
 * @param server: string server URL
 * @return Key
 */
const cacheKey = (server: string) => `fream.clientPlugins.${server}`;

/**
 * Helper Method: Plugin API call with JWT
 * @param path: string path
 * @param init: RequestInit fetch options
 * @return Promise<T> Parsed answer
 */
async function api<T>(path: string, init: RequestInit = {}): Promise<T> {
    const res = await fetch(`${getActiveServer().replace(/\/$/, '')}${path}`, {
        ...init,
        headers: { Authorization: `Bearer ${getAuthToken()}`, ...(init.body ? { 'Content-Type': 'application/json' } : {}), ...(init.headers ?? {}) }
    });
    if (!res.ok) throw new Error(`${res.status} ${await res.text().catch(() => '')}`);
    return res.json();
}

let progressListener: Promise<() => void> | null = null;

/**
 * Helper Method: Shows download progress as toasts
 */
function listenProgress() {
    if (progressListener) return;
    progressListener = listen<{ id: string; received: number; total: number }>('fream://plugin-progress', (e) => {
        pluginDownloads.update((d) => (d[e.payload.id] ? { ...d, [e.payload.id]: { ...d[e.payload.id], received: e.payload.received, total: e.payload.total } } : d));
    });
}

/**
 * Downloads a version if it is not cached yet, with the progress toast
 */
async function ensureCached(p: ServerPlugin, cached: CachedPlugin[]): Promise<string> {
    const hit = cached.find((c) => c.id === p.id && c.versionKey === p.versionKey);
    if (hit) return hit.base;
    listenProgress();
    pluginDownloads.update((d) => ({ ...d, [p.id]: { name: p.name, received: 0, total: 0 } }));
    try {
        const result = await invoke<CachedPlugin>('plugin_install', {
            server: getActiveServer(), token: getAuthToken() ?? '', id: p.id, versionKey: p.versionKey,
            maxBytes: p.client?.maxBytes ?? 0
        });
        return result.base;
    } finally {
        pluginDownloads.update((d) => {
            const { [p.id]: _, ...rest } = d;
            return rest;
        });
    }
}

let loading: Promise<void> | null = null;

/**
 * Loads the plugin list, online: from the server, offline: the last one, asks for consents of new versions and
 * starts the accepted ones, safe to call repeatedly, one run at a time
 */
export function loadClientPlugins(options: { passive?: boolean } = {}): Promise<void> {
    if (!loading) loading = doLoad(options.passive ?? false).finally(() => (loading = null));
    return loading;
}

/**
 * @param passive: boolean other windows, chat, overlay pages: only cached, accepted versions, no questions, no downloads,
 *                nothing removed, the main window does that
 */
async function doLoad(passive: boolean): Promise<void> {
    const server = getActiveServer();
    if (!getAuthToken()) {
        activePlugins.set([]);
        return;
    }
    let list: ServerPlugin[];
    let answers: Record<string, Consent>;
    let online = true;
    try {
        [list, answers] = await Promise.all([api<ServerPlugin[]>('/api/plugins'), api<Record<string, Consent>>('/api/user/plugin-consents')]);
        try {
            if (!passive) localStorage.setItem(cacheKey(server), JSON.stringify({ list, answers }));
        } catch { /* storage full: offline start only without plugins */ }
    } catch {
        online = false;
        try {
            const saved = JSON.parse(localStorage.getItem(cacheKey(server)) ?? '{}');
            list = saved.list ?? [];
            answers = saved.answers ?? {};
        } catch {
            list = [];
            answers = {};
        }
    }
    const withClient = list.filter((p) => p.client);
    offeredPlugins.set(withClient);
    consents.set(answers);

    let cached: CachedPlugin[] = [];
    try {
        cached = await invoke<CachedPlugin[]>('plugin_cached', { server });
    } catch { /* not in Tauri */ }
    let clientVersion = '0.0.0';
    try {
        clientVersion = await getVersion();
    } catch { /* not in Tauri */ }

    const problems: Record<string, string> = {};
    const pending: ServerPlugin[] = [];
    const active: ActivePlugin[] = [];
    for (const p of withClient) {
        if (!versionMatches(p.requiredClient, clientVersion)) {
            problems[p.id] = `requires client ${p.requiredClient}, this is ${clientVersion}`;
            continue;
        }
        const answer = answers[p.id];
        if (!answer || answer.versionKey !== p.versionKey) {
            pending.push(p);
            continue;
        }
        if (!answer.accepted) continue;
        try {
            const base = online && !passive
                ? await ensureCached(p, cached)
                : cached.find((c) => c.id === p.id && c.versionKey === p.versionKey)?.base;
            if (base) active.push({ ...(p as ActivePlugin), base });
        } catch (e) {
            problems[p.id] = String(e);
        }
    }
    // Plugins gone from the server, or no longer allowed: their files go too
    if (online && !passive) {
        for (const c of cached) {
            if (!withClient.some((p) => p.id === c.id)) {
                invoke('plugin_uninstall', { server, id: c.id }).catch(() => {});
            }
        }
    }
    pluginProblems.set(problems);
    pendingConsents.set(passive ? [] : pending);
    activePlugins.set(active);
}

/**
 * Answers the consent question of a plugin version, accepting downloads and starts it
 */
export async function answerConsent(p: ServerPlugin, accepted: boolean): Promise<void> {
    await api(`/api/user/plugin-consents/${p.id}`, { method: 'PUT', body: JSON.stringify({ versionKey: p.versionKey, accepted }) });
    consents.update((c) => ({ ...c, [p.id]: { versionKey: p.versionKey, accepted } }));
    pendingConsents.update((list) => list.filter((x) => x.id !== p.id));
    if (accepted) {
        const cached = await invoke<CachedPlugin[]>('plugin_cached', { server: getActiveServer() }).catch(() => []);
        const base = await ensureCached(p, cached);
        activePlugins.update((list) => [...list.filter((x) => x.id !== p.id), { ...(p as ActivePlugin), base }]);
    } else {
        activePlugins.update((list) => list.filter((x) => x.id !== p.id));
        await invoke('plugin_uninstall', { server: getActiveServer(), id: p.id }).catch(() => {});
    }
}

/**
 * "Later" for a required plugin: asked again at the next start
 */
export function postponeConsent(p: ServerPlugin): void {
    pendingConsents.update((list) => list.filter((x) => x.id !== p.id));
}

/**
 * Forgets the plugins of the server
 */
export function clearClientPlugins(): void {
    activePlugins.set([]);
    pendingConsents.set([]);
    offeredPlugins.set([]);
}

/**
 * Active plugin by id
 * @param id: string plugin id
 * @return ActivePlugin | undefined Plugin, undefined if none
 */
export function activePlugin(id: string): ActivePlugin | undefined {
    return get(activePlugins).find((p) => p.id === id);
}
