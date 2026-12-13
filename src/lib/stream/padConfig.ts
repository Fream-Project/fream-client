import { writable, get } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';
import type { FreamControlId } from '#lib/stream/streamClient.ts';

/**
 * Controllers on THIS, viewing device, read natively in Rust, evdev, see `src-tauri/src/input/native_gamepad.rs`.
 *
 * - `slots`: index = player - 1. Value: a controller id, `kbm`, keyboard + mouse as a controller or '', free
 *   Controllers that are not assigned get the next free player number once they are used, no player limit
 * - `disabled`: controller ids that are never forwarded
 * - `bindings`: per controller id, overrides of the standard layout, `null` = unbound
 */
export type NativeSource = { kind: 'button'; code: number } | { kind: 'axis'; code: number; dir: 1 | -1 };

/**
 * Native pad settings
 */
export interface PadConfig {
    slots: string[];
    disabled: string[];
    bindings: Record<string, Partial<Record<FreamControlId, NativeSource | null>>>;
    deadzone: number;
}

/**
 * Native pad with its current values
 */
export interface NativePadSnapshot {
    id: string;
    name: string;
    enabled: boolean;
    active: boolean;
    /**
     * 0-based player index this controller is forwarded as right now, null = not forwarded
     */
    player: number | null;
    pressed: number[];
    axes: { code: number; value: number }[];
    controls: Record<FreamControlId, number>;
}

export const KBM_SLOT = 'kbm';
const STORAGE_KEY = 'fream_pad_config_v1';
const DEFAULTS: PadConfig = { slots: [], disabled: [], bindings: {}, deadzone: 0.15 };

/**
 * Helper Method: Saved pad config
 * @return PadConfig Config
 */
function load(): PadConfig {
    try {
        const p = JSON.parse(localStorage.getItem(STORAGE_KEY) || '{}');
        return {
            slots: Array.isArray(p?.slots) ? p.slots.filter((s: unknown) => typeof s === 'string') : [],
            disabled: Array.isArray(p?.disabled) ? p.disabled.filter((s: unknown) => typeof s === 'string') : [],
            bindings: p?.bindings && typeof p.bindings === 'object' ? p.bindings : {},
            deadzone: typeof p?.deadzone === 'number' ? p.deadzone : DEFAULTS.deadzone
        };
    } catch {
        return { ...DEFAULTS, slots: [], disabled: [], bindings: {} };
    }
}

export const padConfig = writable<PadConfig>(
    typeof window !== 'undefined' ? load() : { ...DEFAULTS, slots: [], disabled: [], bindings: {} }
);

/**
 * Helper Method: Sends the config to the backend
 * @param cfg: PadConfig config
 */
function pushToRust(cfg: PadConfig) {
    invoke('native_pads_set_config', { config: cfg }).catch(() => {});
}

/**
 * Saves and applies the config
 * @param cfg: PadConfig config
 */
export function savePadConfig(cfg: PadConfig) {
    // Trailing free slots carry no meaning
    const slots = [...cfg.slots];
    while (slots.length > 0 && slots[slots.length - 1] === '') slots.pop();
    const next = { ...cfg, slots };
    try {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    } catch {}
    padConfig.set(next);
    pushToRust(next);
}

if (typeof window !== 'undefined') {
    pushToRust(get(padConfig));
    // Settings and the stream viewer live in different windows: pick up changes made in the other one
    window.addEventListener('storage', (e) => {
        if (e.key === STORAGE_KEY) {
            const cfg = load();
            padConfig.set(cfg);
            pushToRust(cfg);
        }
    });
}

/**
 * Connected pads
 * @return Promise<NativePadSnapshot[]> Pads
 */
export function nativePadsSnapshot(): Promise<NativePadSnapshot[]> {
    return invoke<NativePadSnapshot[]>('native_pads_snapshot').catch(() => []);
}

/**
 * Start, target = streaming peer or stop, null forwarding the native controllers
 */
export function setNativePadForwarding(targetUserId: string | null) {
    invoke('native_pads_set_forwarding', { targetUserId }).catch(() => {});
}

/**
 * 0-based player index of "keyboard + mouse as a controller", or -1
 */
export function kbmPlayerIndex(cfg: PadConfig): number {
    return cfg.slots.indexOf(KBM_SLOT);
}

const BUTTON_NAMES: Record<number, string> = {
    0x130: 'A / South', 0x131: 'B / East', 0x132: 'C', 0x133: 'X / North', 0x134: 'Y / West', 0x135: 'Z',
    0x136: 'LB', 0x137: 'RB', 0x138: 'LT', 0x139: 'RT', 0x13a: 'Select', 0x13b: 'Start', 0x13c: 'Guide',
    0x13d: 'L3', 0x13e: 'R3', 0x220: 'D-Pad ↑', 0x221: 'D-Pad ↓', 0x222: 'D-Pad ←', 0x223: 'D-Pad →'
};
const AXIS_NAMES: Record<number, string> = {
    0x00: 'X', 0x01: 'Y', 0x02: 'Z', 0x03: 'RX', 0x04: 'RY', 0x05: 'RZ', 0x09: 'Gas', 0x0a: 'Brake',
    0x10: 'Hat X', 0x11: 'Hat Y'
};

/**
 * Shown name of a native binding
 * @param src: NativeSource | null | undefined binding
 * @param t: (k: string) => string translate function
 * @return string Text
 */
export function formatNativeSource(src: NativeSource | null | undefined, t: (k: string) => string): string {
    if (src === undefined) return t('controller_config.standard');
    if (src === null) return t('multiplayer.controller.not_bound');
    if (src.kind === 'button') return `${t('multiplayer.controller.pad_btn')} ${BUTTON_NAMES[src.code] ?? `0x${src.code.toString(16)}`}`;
    return `${t('multiplayer.controller.pad_axis')} ${AXIS_NAMES[src.code] ?? `0x${src.code.toString(16)}`} (${src.dir > 0 ? '+' : '−'})`;
}
