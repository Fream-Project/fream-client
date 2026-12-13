import { writable } from 'svelte/store';

/**
 * Whether the stream viewer forwards this device's keyboard resp, mouse to the streaming host, as keyboard and mouse
 * Controllers are configured separately, see `padConfig.ts`.
 */
export interface StreamInputPrefs {
    keyboard: boolean;
    mouse: boolean;
    /**
     * Remote Play: capture the mouse, relative motion, like before instead of showing this device's own cursor
     * and sending its position, needed by games that turn the camera with the mouse
     */
    captureMouse: boolean;
}

const STORAGE_KEY = 'fream_stream_input_prefs_v2';
const DEFAULTS: StreamInputPrefs = { keyboard: true, mouse: true, captureMouse: false };

/**
 * Saved input choices
 * @return StreamInputPrefs Prefs
 */
export function loadStreamInputPrefs(): StreamInputPrefs {
    try {
        const raw = localStorage.getItem(STORAGE_KEY);
        if (raw) {
            const parsed = JSON.parse(raw);
            return {
                keyboard: typeof parsed?.keyboard === 'boolean' ? parsed.keyboard : true,
                mouse: typeof parsed?.mouse === 'boolean' ? parsed.mouse : true,
                captureMouse: parsed?.captureMouse === true
            };
        }
    } catch {}
    return { ...DEFAULTS };
}

export const streamInputPrefs = writable<StreamInputPrefs>(
    typeof window !== 'undefined' ? loadStreamInputPrefs() : { ...DEFAULTS }
);

/**
 * Saves input choices
 * @param prefs: StreamInputPrefs prefs
 */
export function saveStreamInputPrefs(prefs: StreamInputPrefs) {
    try {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
    } catch {}
    streamInputPrefs.set(prefs);
}

// Settings and the stream viewer live in different windows: pick up changes made in the other one
if (typeof window !== 'undefined') {
    window.addEventListener('storage', (e) => {
        if (e.key === STORAGE_KEY) streamInputPrefs.set(loadStreamInputPrefs());
    });
}
