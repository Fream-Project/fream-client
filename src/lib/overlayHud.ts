/**
 * Statistics line of the in-game overlay, FPS, CPU, GPU, memory : what is shown and how
 *
 * Stored in localStorage, `fream_overlay_hud_v1`, the overlay writes it back to the client, so it is kept for the
 * next game. The values come from the overlay process, `overlay_perf_snapshot`, src-tauri/src/system/perf.rs
 */
import { writable } from 'svelte/store';

/**
 * Value the HUD can show
 */
export type HudItem =
    | 'fps'
    | 'frametime'
    | 'frametimeMax'
    | 'fpsLow'
    | 'cpu'
    | 'cpuTemp'
    | 'cpuClock'
    | 'cpuPower'
    | 'cpuCores'
    | 'gpu'
    | 'gpuTemp'
    | 'gpuHotspot'
    | 'gpuMemTemp'
    | 'gpuClock'
    | 'gpuMemClock'
    | 'gpuPower'
    | 'gpuFan'
    | 'vram'
    | 'ram'
    | 'swap'
    | 'battery'
    | 'time';

/**
 * Groups of the settings window, and the order on the line
 */
export const HUD_GROUPS: { key: string; items: HudItem[] }[] = [
    { key: 'frames', items: ['fps', 'frametime', 'frametimeMax', 'fpsLow'] },
    { key: 'cpu', items: ['cpu', 'cpuTemp', 'cpuClock', 'cpuPower', 'cpuCores'] },
    { key: 'gpu', items: ['gpu', 'gpuTemp', 'gpuHotspot', 'gpuMemTemp', 'gpuClock', 'gpuMemClock', 'gpuPower', 'gpuFan', 'vram'] },
    { key: 'memory', items: ['ram', 'swap'] },
    { key: 'system', items: ['battery', 'time'] }
];

export type HudPosition = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';

/**
 * HUD items, place and size
 */
export interface HudSettings {
    enabled: boolean;
    items: Record<HudItem, boolean>;
    position: HudPosition;
    /**
     * One line that grows sideways, or one group per line
     */
    layout: 'row' | 'column';
    size: 'small' | 'medium' | 'large';
    /**
     * Background opacity in percent
     */
    background: number;
    /**
     * Update interval in ms
     */
    interval: number;
    /**
     * Per-core usage as small bars or as numbers
     */
    coreStyle: 'bars' | 'numbers';
    /**
     * Group names, FPS, CPU, GPU  in color
     */
    colored: boolean;
}

const KEY = 'fream_overlay_hud_v1';

const ALL_ITEMS: HudItem[] = HUD_GROUPS.flatMap((g) => g.items);

/**
 * Default HUD settings
 * @return HudSettings Settings
 */
export function defaultHudSettings(): HudSettings {
    const on: HudItem[] = ['fps', 'frametime', 'cpu', 'cpuTemp', 'gpu', 'gpuTemp', 'vram', 'ram'];
    return {
        enabled: false,
        items: Object.fromEntries(ALL_ITEMS.map((i) => [i, on.includes(i)])) as Record<HudItem, boolean>,
        position: 'top-left',
        layout: 'row',
        size: 'medium',
        background: 45,
        interval: 1000,
        coreStyle: 'bars',
        colored: true
    };
}

/**
 * Helper Method: Saved HUD settings
 * @return HudSettings Settings
 */
function load(): HudSettings {
    const base = defaultHudSettings();
    try {
        const saved = JSON.parse(localStorage.getItem(KEY) || '{}') as Partial<HudSettings>;
        return {
            ...base,
            ...saved,
            // Items added in later versions keep their default
            items: { ...base.items, ...(saved.items ?? {}) }
        };
    } catch {
        return base;
    }
}

/**
 * Helper Method: HUD settings store, saved on change
 * @return Store
 */
function createStore() {
    const store = writable<HudSettings>(typeof localStorage === 'undefined' ? defaultHudSettings() : load());
    store.subscribe((value) => {
        try {
            localStorage.setItem(KEY, JSON.stringify(value));
        } catch {
            // ignore
        }
    });
    return store;
}

export const hudSettings = createStore();

/**
 * Reads the settings again, the overlay gets the client storage only after its modules are loaded
 * and follows later changes of the client
 */
export function reloadHudSettings() {
    hudSettings.set(load());
}

export const HUD_STORAGE_KEY = KEY;

/**
 * Values from `overlay_perf_snapshot`, null: not available on this system
 */
export interface PerfSnapshot {
    fps: number | null;
    frametimeMs: number | null;
    frametimeMaxMs: number | null;
    fpsLow1: number | null;
    cpuUsage: number | null;
    cpuCores: number[];
    cpuMhz: number | null;
    cpuTemp: number | null;
    cpuPowerW: number | null;
    gpuName: string | null;
    gpuUsage: number | null;
    gpuTemp: number | null;
    gpuHotspot: number | null;
    gpuMemTemp: number | null;
    gpuMhz: number | null;
    gpuMemMhz: number | null;
    gpuPowerW: number | null;
    gpuFanRpm: number | null;
    vramUsedMb: number | null;
    vramTotalMb: number | null;
    ramUsedMb: number | null;
    ramTotalMb: number | null;
    swapUsedMb: number | null;
    swapTotalMb: number | null;
    batteryPercent: number | null;
    batteryWatts: number | null;
    batteryCharging: boolean | null;
}

/**
 * This system provides the value of `item`, judged from one snapshot
 * Missing hardware like no battery or no fan sensor gets no empty column
 * Frame values always count, they only start once the game draws
 */
export function itemAvailable(item: HudItem, s: PerfSnapshot | null): boolean {
    if (!s) return true;
    switch (item) {
        case 'fps': case 'frametime': case 'frametimeMax': case 'fpsLow': case 'time': return true;
        case 'cpu': return s.cpuUsage !== null;
        case 'cpuTemp': return s.cpuTemp !== null;
        case 'cpuClock': return s.cpuMhz !== null;
        case 'cpuPower': return s.cpuPowerW !== null;
        case 'cpuCores': return s.cpuCores.length > 0;
        case 'gpu': return s.gpuUsage !== null;
        case 'gpuTemp': return s.gpuTemp !== null;
        case 'gpuHotspot': return s.gpuHotspot !== null;
        case 'gpuMemTemp': return s.gpuMemTemp !== null;
        case 'gpuClock': return s.gpuMhz !== null;
        case 'gpuMemClock': return s.gpuMemMhz !== null;
        case 'gpuPower': return s.gpuPowerW !== null;
        case 'gpuFan': return s.gpuFanRpm !== null;
        case 'vram': return s.vramTotalMb !== null;
        case 'ram': return s.ramTotalMb !== null;
        case 'swap': return !!s.swapTotalMb;
        case 'battery': return s.batteryPercent !== null;
    }
}

/**
 * A number padded to a fixed width, the line must not move when e.g. the FPS go from 99 to 100. `null` -> a dash
 * at the same width
 */
export function fixed(value: number | null | undefined, width: number, decimals = 0): string {
    if (value === null || value === undefined || !Number.isFinite(value)) return '-'.padStart(width, ' ');
    return value.toFixed(decimals).padStart(width, ' ');
}
