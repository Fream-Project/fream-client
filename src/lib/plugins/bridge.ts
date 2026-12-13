/**
 * The only way plugin pages talk to the client: `postMessage` between the sandboxed plugin iframe and this host Every
 * request is checked against what the plugin may do, its own backend endpoints, the network addresses of its
 * manifest, the user's rights. The SDK for plugin authors, `fream-plugin-sdk.js` wraps these messages
 *
 * plugin -> host: {fream: 1, type: 'hello'} | {fream: 1, type: 'call', id, method, params} | {fream: 1, type: 'resize', height}
 * host -> plugin: {fream: 1, type: 'init'} | {fream: 1, type: 'result', id, result | error} | {fream: 1, type: 'event', name, data}
 */
import { invoke } from '@tauri-apps/api/core';
import { goto } from '$app/navigation';
import { get } from 'svelte/store';
import { locale } from 'svelte-i18n';
import { getActiveServer, getAuthToken } from '#lib/api.ts';
import { can } from '#lib/stores/permissionStore.ts';
import type { ActivePlugin, PluginSlotName } from './clientPlugins';
import { nativeOn, nativeSend, nativeStart, nativeStop } from './nativePlugins';

/**
 * Frames of native plugins that listen to their program, one subscription per plugin
 */
const nativeSubscribed = new Set<string>();

/**
 * Plugin and place of a frame
 */
export interface FrameInfo {
    plugin: ActivePlugin;
    slot: PluginSlotName;
    context: Record<string, unknown>;
    onResize?: (height: number) => void;
}

const frames = new Map<Window, FrameInfo>();
let listening = false;

/**
 * Lets a plugin frame call the bridge
 * @param win: Window frame window
 * @param info: FrameInfo plugin and place
 * @return,  Function to unregister
 */
export function registerFrame(win: Window, info: FrameInfo): () => void {
    startListening();
    frames.set(win, info);
    return () => frames.delete(win);
}

const uiListeners = new Map<string, Set<(data: unknown) => void>>();

/**
 * ui plugins, running in the window itself listening for their server messages
 */
export function registerUiListener(pluginId: string, fn: (data: unknown) => void): () => void {
    const set = uiListeners.get(pluginId) ?? new Set();
    set.add(fn);
    uiListeners.set(pluginId, set);
    return () => set.delete(fn);
}

/**
 * Sends an event to every frame of a plugin, e.g. a server message `plugin.<id>.<type>`.
 */
export function emitToPlugin(pluginId: string, name: string, data: unknown): void {
    for (const [win, info] of frames) {
        if (info.plugin.id === pluginId) post(win, { type: 'event', name, data });
    }
    if (name === 'message') {
        for (const fn of uiListeners.get(pluginId) ?? []) {
            try {
                fn(data);
            } catch (e) {
                console.error(`[Plugins] ${pluginId}: message listener failed`, e);
            }
        }
    }
}

/**
 * A server message for a plugin, system message type `plugin.<id>.<type>`.
 */
export function deliverPluginMessage(rawType: string, payload: unknown): boolean {
    const m = /^plugin\.([a-z0-9][a-z0-9-]{1,39})\.([a-z0-9][a-z0-9_-]{0,39})$/.exec(rawType);
    if (!m) return false;
    let data: unknown = payload;
    if (typeof payload === 'string') {
        try {
            data = JSON.parse(payload);
        } catch { /* plain text */ }
    }
    emitToPlugin(m[1], 'message', { type: m[2], payload: data });
    return true;
}

/**
 * Helper Method: Sends a message to a frame
 * @param win: Window frame window
 * @param message: Record<string, unknown> message
 */
function post(win: Window, message: Record<string, unknown>) {
    // Sandboxed frames have an opaque origin: '*' is the only target that reaches them, the window is the check
    win.postMessage({ fream: 1, ...message }, '*');
}

/**
 * Helper Method: Listens for frame messages once
 */
function startListening() {
    if (listening) return;
    listening = true;
    window.addEventListener('message', (event) => {
        const win = event.source as Window | null;
        if (!win) return;
        const info = frames.get(win);
        const data = event.data;
        if (!info || !data || data.fream !== 1) return;
        if (data.type === 'hello') {
            post(win, {
                type: 'init',
                pluginId: info.plugin.id,
                version: info.plugin.version,
                slot: info.slot,
                context: info.context,
                locale: get(locale) ?? 'en',
                user: { id: localStorage.getItem('userId') ?? '' },
                theme: themeTokens()
            });
        } else if (data.type === 'resize' && typeof data.height === 'number') {
            info.onResize?.(Math.max(0, Math.min(5000, data.height)));
        } else if (data.type === 'call' && typeof data.id === 'number' && typeof data.method === 'string') {
            handle(info, data.method, data.params ?? {}).then(
                (result) => post(win, { type: 'result', id: data.id, result }),
                (e) => post(win, { type: 'result', id: data.id, error: e instanceof Error ? e.message : String(e) })
            );
        }
    });
}

/**
 * CSS variables of the client, so plugin pages can look like it
 */
export const THEME_DEFAULTS: Record<string, string> = {
    '--fream-bg': '#1b2838',
    '--fream-bg-panel': '#10141b',
    '--fream-bg-raised': '#2a3f5a',
    '--fream-text': '#c6d4df',
    '--fream-text-strong': '#ffffff',
    '--fream-text-muted': '#8f98a0',
    '--fream-accent': '#66c0f4',
    '--fream-border': 'rgba(255, 255, 255, 0.08)',
    '--fream-danger': '#e5534b',
    '--fream-success': '#5ba32b'
};

/**
 * Design values of the client, a theme plugin may change them with --fream-* variables on :root
 */
function themeTokens(): Record<string, string> {
    const style = getComputedStyle(document.documentElement);
    const tokens: Record<string, string> = {};
    for (const [name, fallback] of Object.entries(THEME_DEFAULTS)) {
        tokens[name] = style.getPropertyValue(name).trim() || fallback;
    }
    return tokens;
}

/**
 * Network addresses the plugin declared: exact origin match, or '*' for any
 */
export function networkAllowed(network: string[], url: string): boolean {
    let origin: string;
    try {
        const u = new URL(url);
        if (u.protocol !== 'https:' && u.protocol !== 'http:') return false;
        origin = u.origin;
    } catch {
        return false;
    }
    return network.some((n) => n === '*' || n.replace(/\/$/, '') === origin);
}

/**
 * Answer of a plugin network call
 */
export interface PluginHttpResult {
    status: number;
    headers: Record<string, string>;
    /**
     * The body as text for textual content types, JSON, XML, text, otherwise null
     */
    body: string | null;
    /**
     * The raw body, always set, binary content such as images and videos
     */
    bodyBase64: string;
}

/**
 * HTTP request of a plugin, levels sandbox and ui through the client core, so the target needs no CORS, only the
 * addresses the plugin declares in `network` of its plugin.json are allowed
 */
export async function pluginHttp(
    network: string[],
    url: string,
    options: { method?: string; headers?: Record<string, string>; body?: unknown } = {}
): Promise<PluginHttpResult> {
    if (!networkAllowed(network, url)) throw new Error(`address not declared in plugin.json: ${url}`);
    const result = await invoke<{ status: number; headers: Record<string, string>; body: string }>('plugin_http', {
        url,
        method: String(options.method ?? 'GET'),
        headers: options.headers ?? {},
        bodyBase64: options.body !== undefined ? base64FromText(typeof options.body === 'string' ? options.body : JSON.stringify(options.body)) : null
    });
    const type = Object.entries(result.headers).find(([k]) => k.toLowerCase() === 'content-type')?.[1] ?? '';
    const textual = /^(text\/|application\/(json|xml|javascript))/.test(type) || type.includes('+json') || type.includes('+xml');
    return { status: result.status, headers: result.headers, body: textual ? textFromBase64(result.body) : null, bodyBase64: result.body };
}

/**
 * Helper Method: Base64 of a text
 * @param text: string text
 * @return string Base64
 */
function base64FromText(text: string): string {
    const bytes = new TextEncoder().encode(text);
    let s = '';
    for (const b of bytes) s += String.fromCharCode(b);
    return btoa(s);
}

/**
 * Helper Method: Text of base64
 * @param b64: string base64
 * @return string Text
 */
function textFromBase64(b64: string): string {
    const raw = atob(b64);
    const bytes = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
    return new TextDecoder().decode(bytes);
}

/**
 * Helper Method: Storage key of device settings
 * @param pluginId: string plugin id
 * @return Key
 */
const deviceKey = (pluginId: string) => `fream.pluginSettings.${getActiveServer()}.${pluginId}`;

/**
 * Helper Method: Runs a bridge call of a plugin
 * @param info: FrameInfo plugin and place
 * @param method: string method
 * @param params: Record<string, any> parameters
 * @return Promise<unknown> Result
 */
async function handle(info: FrameInfo, method: string, params: Record<string, any>): Promise<unknown> {
    const id = info.plugin.id;
    const server = getActiveServer().replace(/\/$/, '');
    switch (method) {
        case 'api.request': {
            // Only the plugin's own backend endpoints, with the user's login
            const path = String(params.path ?? '');
            if (!path.startsWith('/') || path.includes('..') || path.includes('\\')) throw new Error('invalid path');
            const res = await fetch(`${server}/api/plugins/${id}${path}`, {
                method: String(params.method ?? 'GET'),
                headers: { Authorization: `Bearer ${getAuthToken()}`, ...(params.body !== undefined ? { 'Content-Type': 'application/json' } : {}) },
                body: params.body !== undefined ? (typeof params.body === 'string' ? params.body : JSON.stringify(params.body)) : undefined
            });
            return { status: res.status, contentType: res.headers.get('content-type') ?? '', body: await res.text() };
        }
        case 'http.request':
            return pluginHttp(info.plugin.client.network, String(params.url ?? ''), {
                method: params.method as string | undefined,
                headers: params.headers as Record<string, string> | undefined,
                body: params.body
            });
        case 'permissions.has':
            return get(can)(String(params.key ?? ''));
        case 'settings.get': {
            if (params.scope === 'device') {
                try {
                    return JSON.parse(localStorage.getItem(deviceKey(id)) ?? '{}');
                } catch {
                    return {};
                }
            }
            const res = await fetch(`${server}/api/user/plugin-settings/${id}`, { headers: { Authorization: `Bearer ${getAuthToken()}` } });
            if (!res.ok) throw new Error(`settings: ${res.status}`);
            return res.json();
        }
        case 'settings.set': {
            const value = params.value ?? {};
            if (typeof value !== 'object' || Array.isArray(value)) throw new Error('settings must be an object');
            const json = JSON.stringify(value);
            if (params.scope === 'device') {
                if (json.length > 64 * 1024) throw new Error('settings too large');
                localStorage.setItem(deviceKey(id), json);
                return true;
            }
            const res = await fetch(`${server}/api/user/plugin-settings/${id}`, {
                method: 'PUT', headers: { Authorization: `Bearer ${getAuthToken()}`, 'Content-Type': 'application/json' }, body: json
            });
            if (!res.ok) throw new Error(`settings: ${res.status}`);
            return true;
        }
        case 'toast':
            window.dispatchEvent(new CustomEvent('fream:plugin-toast', {
                detail: { pluginId: id, name: info.plugin.name, title: String(params.title ?? '').slice(0, 120), body: String(params.body ?? '').slice(0, 500) }
            }));
            return true;
        case 'native.start': {
            if (info.plugin.client.level !== 'native') throw new Error('only plugins of level native have a program');
            if (window.self !== window.top) throw new Error('native programs run only in the main window');
            await nativeStart(info.plugin);
            if (!nativeSubscribed.has(id)) {
                nativeSubscribed.add(id);
                nativeOn(id, (message) => emitToPlugin(id, 'native', message));
            }
            return true;
        }
        case 'native.send':
            if (info.plugin.client.level !== 'native') throw new Error('only plugins of level native have a program');
            await nativeSend(id, params.message);
            return true;
        case 'native.stop':
            if (info.plugin.client.level !== 'native') throw new Error('only plugins of level native have a program');
            await nativeStop(id);
            return true;
        case 'navigate': {
            const to = String(params.to ?? '');
            if (to === 'page') return goto(`/screens/plugin/${id}`);
            if (/^\/screens\/[a-z0-9/_-]*$/.test(to)) return goto(to);
            throw new Error('navigate: only "page" or a /screens/... path');
        }
        default:
            throw new Error(`unknown method ${method}`);
    }
}
