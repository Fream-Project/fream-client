/**
 * Level "native", phase 9c: the plugin's own program for this platform, started on request (fream.native.start()),
 * talked to with JSON values, one per line, stopped when the plugin stops, runs in the main window's process only:
 * other windows, overlay cannot reach it
 */
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getActiveServer } from '#lib/api.ts';
import type { ActivePlugin } from './clientPlugins';

type Listener = (message: unknown) => void;
const listeners = new Map<string, Set<Listener>>();
const exitListeners = new Map<string, Set<() => void>>();
let listening: Promise<unknown> | null = null;

/**
 * Helper Method: Forwards helper lines to the frames
 */
function startListening() {
    if (listening) return;
    listening = listen<{ id: string; line: string | null; exited: boolean }>('fream://plugin-native', (e) => {
        const { id, line, exited } = e.payload;
        if (exited) {
            for (const fn of exitListeners.get(id) ?? []) fn();
            return;
        }
        if (line == null) return;
        let message: unknown;
        try {
            message = JSON.parse(line);
        } catch {
            message = { raw: line };
        }
        for (const fn of listeners.get(id) ?? []) {
            try {
                fn(message);
            } catch (err) {
                console.error(`[Plugins] ${id}: native listener failed`, err);
            }
        }
    });
}

let platformCache: string | null = null;

/**
 * Platform name of the client
 * @return Promise<string> Platform
 */
export async function nativePlatform(): Promise<string> {
    if (!platformCache) platformCache = await invoke<string>('plugin_native_platform');
    return platformCache;
}

/**
 * The program of this platform, or null if the plugin has none for it
 */
export async function nativeProgram(p: ActivePlugin): Promise<{ file: string; sha256: string } | null> {
    const platform = await nativePlatform();
    const file = p.client.native?.[platform];
    const sha256 = p.client.nativeSha256?.[platform];
    return file && sha256 ? { file, sha256 } : null;
}

/**
 * Starts the native helper of a plugin
 * @param p: ActivePlugin plugin
 */
export async function nativeStart(p: ActivePlugin): Promise<void> {
    if (p.client.level !== 'native') throw new Error('only plugins of level native have a program');
    const program = await nativeProgram(p);
    if (!program) throw new Error(`no program for this platform (${await nativePlatform()})`);
    startListening();
    await invoke('plugin_native_start', {
        server: getActiveServer(), id: p.id, versionKey: p.versionKey, file: program.file, sha256: program.sha256
    });
}

/**
 * Sends a message to a helper
 * @param pluginId: string plugin id
 * @param message: unknown message
 */
export function nativeSend(pluginId: string, message: unknown): Promise<void> {
    return invoke('plugin_native_send', { id: pluginId, line: JSON.stringify(message) });
}

/**
 * Stops a helper
 * @param pluginId: string plugin id
 */
export function nativeStop(pluginId: string): Promise<void> {
    return invoke('plugin_native_stop', { id: pluginId });
}

/**
 * @returns unsubscribe
 */
export function nativeOn(pluginId: string, fn: Listener): () => void {
    startListening();
    const set = listeners.get(pluginId) ?? new Set();
    set.add(fn);
    listeners.set(pluginId, set);
    return () => set.delete(fn);
}

/**
 * @returns unsubscribe
 */
export function nativeOnExit(pluginId: string, fn: () => void): () => void {
    startListening();
    const set = exitListeners.get(pluginId) ?? new Set();
    set.add(fn);
    exitListeners.set(pluginId, set);
    return () => set.delete(fn);
}
