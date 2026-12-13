/**
 * Level "ui", phase 9b: the plugin's ES module, `script` in plugin.json runs inside the client's windows with the
 * client's full access, stable docking points so plugins survive Fream updates:
 *   fream.pages.replace(route, mount)      replace a whole page, route id, e.g. '/screens/library/game/[id]'
 *   fream.areas.add(name, mount)           insert into a named area, see UI_AREAS
 *   fream.notifications.intercept(fn)      change or swallow notifications, return null
 *   fream.theme.set({'--fream-accent': '#f60'})   design variables
 *   fream.nav.add({label, href})           navigation entries
 * plus api / http / server.request / invoke / settings / toast / navigate / on('message') and the page itself, DOM
 * changes outside the docking points may break with updates
 *
 * Protection: a plugin whose activation crashed or hung the client is skipped at the next start, until a new version
 * or the user enables it again, `--safe-mode` starts without any ui plugin
 */
import { invoke } from '@tauri-apps/api/core';
import { goto } from '$app/navigation';
import { get, writable } from 'svelte/store';
import { locale } from 'svelte-i18n';
import { getActiveServer, getAuthToken } from '#lib/api.ts';
import { can } from '#lib/stores/permissionStore.ts';
import { pluginFileUrl, pluginProblems, type ActivePlugin } from './clientPlugins';
import { pluginHttp, registerUiListener } from './bridge';
import { nativeOn, nativeOnExit, nativeSend, nativeStart, nativeStop } from './nativePlugins';

export type MountFn = (container: HTMLElement, context: Record<string, unknown>) => void | (() => void);

/**
 * Named areas core pages offer, PluginArea components
 */
export const UI_AREAS = [
    'navbar.end', 'footer.end', 'catalog.top', 'catalog.game.bottom', 'library.top', 'library.game.top',
    'library.game.bottom', 'profile.top', 'profile.edit.media', 'settings.top', 'downloads.top', 'chat.top'
] as const;

/**
 * Context of the area `profile.edit.media`: one per media slot of the profile editor, next to its upload button `use`
 * uploads a file into the slot exactly like a file the user picked, same checks, same progress, the page shows the
 * result
 */
export interface ProfileMediaAreaContext {
    slot: 'picture' | 'frame' | 'background' | 'card-background';
    /**
     * MIME types the server accepts for this slot, e.g. `video/webm`.
     */
    formats(): string[];
    /**
     * Largest file in MB, -1 = no limit
     */
    maxSizeMb(): number;
    /**
     * An upload of the page is running
     */
    busy(): boolean;
    use(file: File): Promise<{ ok: boolean; error?: string }>;
}

/**
 * Levels whose script runs inside the client: ui, and native, which includes ui
 */
export function runsScript(level: string): boolean {
    return level === 'ui' || level === 'native';
}

export type NotificationInfo = { title: string; action: string; detail: string; kind: string };
type Interceptor = (n: NotificationInfo) => NotificationInfo | null | undefined | void;

export const pageOverrides = writable<Record<string, { pluginId: string; mount: MountFn }>>({});
export const areaMounts = writable<Record<string, { pluginId: string; mount: MountFn }[]>>({});
export const uiNavEntries = writable<{ pluginId: string; label: string; href: string }[]>([]);
export const safeMode = writable(false);
const interceptors: { pluginId: string; fn: Interceptor }[] = [];
const themeVars = new Map<string, Set<string>>();

/**
 * A running ui plugin: what to undo when it stops
 */
const running = new Map<string, { versionKey: string; cleanups: (() => void)[] }>();

/**
 * Helper Method: Storage key of the starting plugin
 * @param windowKind: string window kind
 * @return Key
 */
const STARTING_KEY = (windowKind: string) => `fream.uiPluginStarting.${windowKind}`;
const SKIPPED_KEY = 'fream.uiPluginsSkipped';

/**
 * Helper Method: Plugins skipped after a crash
 * @return Record<string, string> Map id to version
 */
function skipped(): Record<string, string> {
    try {
        return JSON.parse(localStorage.getItem(SKIPPED_KEY) ?? '{}');
    } catch {
        return {};
    }
}

/**
 * The user enables a skipped plugin again, settings
 */
export function clearSkipped(pluginId: string): void {
    const s = skipped();
    delete s[pluginId];
    localStorage.setItem(SKIPPED_KEY, JSON.stringify(s));
}

/**
 * Plugin is skipped
 * @param p: ActivePlugin plugin
 * @return boolean true if skipped
 */
export function isSkipped(p: ActivePlugin): boolean {
    return skipped()[p.id] === p.versionKey;
}

/**
 * Helper Method: Shows a plugin problem
 * @param id: string plugin id
 * @param text: string message
 */
function problem(id: string, text: string) {
    pluginProblems.update((p) => ({ ...p, [id]: text }));
}

/**
 * Runs notifications through the plugins, main window toasts, null = swallowed
 */
export function applyNotificationInterceptors(n: NotificationInfo): NotificationInfo | null {
    let current: NotificationInfo = n;
    for (const { pluginId, fn } of interceptors) {
        try {
            const result = fn({ ...current });
            if (result === null) return null;
            if (result && typeof result === 'object') current = { ...current, ...result };
        } catch (e) {
            console.error(`[Plugins] ${pluginId}: notification interceptor failed`, e);
        }
    }
    return current;
}

/**
 * Helper Method: Stops a plugin
 * @param id: string plugin id
 */
function stop(id: string) {
    const r = running.get(id);
    if (!r) return;
    for (const c of r.cleanups.reverse()) {
        try {
            c();
        } catch (e) {
            console.error(`[Plugins] ${id}: cleanup failed`, e);
        }
    }
    running.delete(id);
}

/**
 * Starts / stops ui plugins so exactly the given ones run in this window
 * @param windowKind: string main, chat, overlay, notification, multiplayer or embedded, given to the plugin
 */
export async function syncUiPlugins(plugins: ActivePlugin[], windowKind: string): Promise<void> {
    let safe = false;
    try {
        safe = await invoke<boolean>('client_safe_mode');
    } catch { /* not in Tauri */ }
    safeMode.set(safe);
    const wanted = safe ? [] : plugins.filter((p) => runsScript(p.client.level) && p.client.script);

    for (const id of [...running.keys()]) {
        const w = wanted.find((p) => p.id === id);
        if (!w || w.versionKey !== running.get(id)!.versionKey) stop(id);
    }

    // A plugin whose start did not finish last time, crash / hang: skipped from now on
    const startingKey = STARTING_KEY(windowKind);
    const leftOver = localStorage.getItem(startingKey);
    if (leftOver) {
        try {
            const { id, versionKey } = JSON.parse(leftOver);
            const s = skipped();
            s[id] = versionKey;
            localStorage.setItem(SKIPPED_KEY, JSON.stringify(s));
        } catch { /* broken entry */ }
        localStorage.removeItem(startingKey);
    }

    for (const p of wanted) {
        if (running.has(p.id)) continue;
        if (isSkipped(p)) {
            problem(p.id, 'skipped: it broke the start of the client last time');
            continue;
        }
        localStorage.setItem(startingKey, JSON.stringify({ id: p.id, versionKey: p.versionKey }));
        try {
            await start(p, windowKind);
        } catch (e) {
            stop(p.id);
            problem(p.id, `could not start: ${e instanceof Error ? e.message : String(e)}`);
            console.error(`[Plugins] ${p.id} failed to start`, e);
        } finally {
            localStorage.removeItem(startingKey);
        }
    }
}

/**
 * Helper Method: Starts the UI part of a plugin
 * @param p: ActivePlugin plugin
 * @param windowKind: string window kind
 */
async function start(p: ActivePlugin, windowKind: string): Promise<void> {
    const cleanups: (() => void)[] = [];
    running.set(p.id, { versionKey: p.versionKey, cleanups });
    /**
     * Helper Method: Stops the native helper
     */
    const stopNative = () => {
        void nativeStop(p.id).catch(() => {});
    };
    const server = getActiveServer().replace(/\/$/, '');

    const api = {
        info: { pluginId: p.id, version: p.version, window: windowKind, locale: get(locale) ?? 'en', areas: [...UI_AREAS] },
        pages: {
            replace(route: string, mount: MountFn) {
                const current = get(pageOverrides)[route];
                if (current && current.pluginId !== p.id) {
                    problem(p.id, `page ${route} is already replaced by ${current.pluginId}`);
                    return;
                }
                pageOverrides.update((o) => ({ ...o, [route]: { pluginId: p.id, mount } }));
                cleanups.push(() => pageOverrides.update((o) => {
                    const { [route]: _, ...rest } = o;
                    return o[route]?.pluginId === p.id ? rest : o;
                }));
            }
        },
        areas: {
            add(name: string, mount: MountFn) {
                if (!(UI_AREAS as readonly string[]).includes(name)) throw new Error(`unknown area ${name}`);
                const entry = { pluginId: p.id, mount };
                areaMounts.update((a) => ({ ...a, [name]: [...(a[name] ?? []), entry] }));
                cleanups.push(() => areaMounts.update((a) => ({ ...a, [name]: (a[name] ?? []).filter((x) => x !== entry) })));
            }
        },
        notifications: {
            intercept(fn: Interceptor) {
                const entry = { pluginId: p.id, fn };
                interceptors.push(entry);
                cleanups.push(() => {
                    const i = interceptors.indexOf(entry);
                    if (i >= 0) interceptors.splice(i, 1);
                });
            }
        },
        theme: {
            set(vars: Record<string, string>) {
                const mine = themeVars.get(p.id) ?? new Set<string>();
                for (const [k, v] of Object.entries(vars)) {
                    if (!k.startsWith('--')) continue;
                    document.documentElement.style.setProperty(k, v);
                    mine.add(k);
                }
                themeVars.set(p.id, mine);
                cleanups.push(() => {
                    for (const k of themeVars.get(p.id) ?? []) document.documentElement.style.removeProperty(k);
                    themeVars.delete(p.id);
                });
            }
        },
        nav: {
            add(entry: { label: string; href: string }) {
                const e = { pluginId: p.id, label: String(entry.label), href: String(entry.href) };
                uiNavEntries.update((n) => [...n, e]);
                cleanups.push(() => uiNavEntries.update((n) => n.filter((x) => x !== e)));
            }
        },
        /**
         * The plugin's own backend, /api/plugins/<id><path>.
         */
        async api(path: string, options: { method?: string; body?: unknown } = {}) {
            const res = await fetch(`${server}/api/plugins/${p.id}${path}`, {
                method: options.method ?? 'GET',
                headers: { Authorization: `Bearer ${getAuthToken()}`, ...(options.body !== undefined ? { 'Content-Type': 'application/json' } : {}) },
                body: options.body === undefined ? undefined : typeof options.body === 'string' ? options.body : JSON.stringify(options.body)
            });
            const body = await res.text();
            let json: unknown = null;
            try {
                json = JSON.parse(body);
            } catch { /* not JSON */ }
            return { status: res.status, body, json };
        },
        /**
         * External addresses declared in `network` of plugin.json, without CORS, binary bodies as base64
         */
        http: (url: string, options: { method?: string; headers?: Record<string, string>; body?: unknown } = {}) =>
            pluginHttp(p.client.network, url, options),
        /**
         * Any Fream API endpoint with the user's login, level ui has the client's access
         */
        server: {
            request(path: string, init: RequestInit = {}) {
                return fetch(`${server}${path}`, { ...init, headers: { Authorization: `Bearer ${getAuthToken()}`, ...(init.headers ?? {}) } });
            }
        },
        invoke: (cmd: string, args?: Record<string, unknown>) => invoke(cmd, args),
        hasPermission: (key: string) => get(can)(key),
        navigate: (to: string) => goto(to),
        toast(title: string, body: string) {
            window.dispatchEvent(new CustomEvent('fream:plugin-toast', { detail: { pluginId: p.id, name: p.name, title, body } }));
        },
        settings: {
            async get(scope: 'user' | 'device' = 'user') {
                if (scope === 'device') {
                    try {
                        return JSON.parse(localStorage.getItem(`fream.pluginSettings.${getActiveServer()}.${p.id}`) ?? '{}');
                    } catch {
                        return {};
                    }
                }
                const res = await fetch(`${server}/api/user/plugin-settings/${p.id}`, { headers: { Authorization: `Bearer ${getAuthToken()}` } });
                return res.ok ? res.json() : {};
            },
            async set(scope: 'user' | 'device', value: Record<string, unknown>) {
                const json = JSON.stringify(value ?? {});
                if (scope === 'device') {
                    localStorage.setItem(`fream.pluginSettings.${getActiveServer()}.${p.id}`, json);
                    return true;
                }
                const res = await fetch(`${server}/api/user/plugin-settings/${p.id}`, {
                    method: 'PUT', headers: { Authorization: `Bearer ${getAuthToken()}`, 'Content-Type': 'application/json' }, body: json
                });
                return res.ok;
            }
        },
        on(name: string, fn: (data: unknown) => void) {
            if (name !== 'message') return;
            cleanups.push(registerUiListener(p.id, fn));
        },
        /**
         * URL of a file of the plugin, images, styles
         */
        file: (path: string) => pluginFileUrl(p.base, path),
        /**
         * Level native: the plugin's own program, JSON values, one per line, only in the main window, the program
         * stops with the plugin
         */
        native: {
            available: p.client.level === 'native' && windowKind === 'main',
            async start() {
                if (windowKind !== 'main') throw new Error('native programs run only in the main window');
                await nativeStart(p);
                if (!cleanups.includes(stopNative)) cleanups.push(stopNative);
            },
            send: (message: unknown) => nativeSend(p.id, message),
            stop: () => nativeStop(p.id),
            on(fn: (message: unknown) => void) {
                cleanups.push(nativeOn(p.id, fn));
            },
            onExit(fn: () => void) {
                cleanups.push(nativeOnExit(p.id, fn));
            }
        }
    };

    const module = await import(/* @vite-ignore */ pluginFileUrl(p.base, p.client.script!));
    if (typeof module.activate !== 'function') throw new Error('the script exports no activate(fream)');
    const result = await Promise.race([
        Promise.resolve(module.activate(api)),
        new Promise((_, reject) => setTimeout(() => reject(new Error('activate() took longer than 10 s')), 10_000))
    ]);
    if (typeof result === 'function') cleanups.push(result as () => void);
    if (typeof module.deactivate === 'function') cleanups.push(() => module.deactivate());
}
