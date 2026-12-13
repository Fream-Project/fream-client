/**
 * Settings and helpers of the in-game overlay, see src-tauri/src/overlay
 */

/**
 * "false" = games start without gamescope / overlay
 */
export const OVERLAY_ENABLED_KEY = 'fream_overlay_enabled';
/**
 * Start page of the overlay's web browser
 */
export const OVERLAY_BROWSER_HOME_KEY = 'fream_overlay_browser_home';
export const DEFAULT_BROWSER_HOME = 'https://duckduckgo.com/';
/**
 * Key combination that opens / closes the overlay: modifiers and the physical key, `KeyboardEvent.code` joined
 * with `+`, e.g. `Shift+Tab`, `Ctrl+Shift+KeyO`, `F12`, same format as src-tauri/src/overlay/hotkey.rs
 */
export const OVERLAY_HOTKEY_KEY = 'fream_overlay_hotkey';
export const DEFAULT_OVERLAY_HOTKEY = 'Shift+Tab';

const MODIFIER_CODES = new Set([
    'ShiftLeft', 'ShiftRight', 'ControlLeft', 'ControlRight', 'AltLeft', 'AltRight', 'MetaLeft', 'MetaRight',
    'CapsLock', 'NumLock'
]);
/**
 * Keys that may be used without a modifier, they do nothing in a game's text input
 */
const STANDALONE_KEYS = /^(F([1-9]|1[0-9]|2[0-4])|Insert|Home|End|PageUp|PageDown|Pause|ScrollLock|PrintScreen)$/;

/**
 * Saved overlay hotkey
 * @return string Hotkey text
 */
export function overlayHotkey(): string {
    try {
        return localStorage.getItem(OVERLAY_HOTKEY_KEY) || DEFAULT_OVERLAY_HOTKEY;
    } catch {
        return DEFAULT_OVERLAY_HOTKEY;
    }
}

/**
 * State of recording a hotkey
 */
export type HotkeyCapture =
    /**
     * Still only modifiers held: keep waiting
     */
    | { kind: 'pending' }
    /**
     * A plain letter / digit /  without a modifier would fire while typing
     */
    | { kind: 'needs_modifier' }
    | { kind: 'done'; hotkey: string };

/**
 * Turns a key press into a hotkey, settings: "press the new combination".
 */
export function hotkeyFromEvent(e: KeyboardEvent): HotkeyCapture {
    if (MODIFIER_CODES.has(e.code) || !e.code) return { kind: 'pending' };
    const mods: string[] = [];
    if (e.ctrlKey) mods.push('Ctrl');
    if (e.shiftKey) mods.push('Shift');
    if (e.altKey) mods.push('Alt');
    if (e.metaKey) mods.push('Super');
    if (mods.length === 0 && !STANDALONE_KEYS.test(e.code)) return { kind: 'needs_modifier' };
    return { kind: 'done', hotkey: [...mods, e.code].join('+') };
}

/**
 * `Ctrl+Shift+KeyO` -> `Strg + Umschalt + O`, modifier names from i18n
 */
export function formatHotkey(hotkey: string, t: (key: string) => string): string {
    const parts = hotkey.split('+').filter(Boolean);
    const code = parts.pop() ?? '';
    const names: Record<string, string> = {
        Ctrl: t('overlay.settings.key_ctrl'),
        Shift: t('overlay.settings.key_shift'),
        Alt: t('overlay.settings.key_alt'),
        Super: t('overlay.settings.key_super')
    };
    const key = code.replace(/^Key/, '').replace(/^Digit/, '').replace(/^Numpad/, 'Num ');
    return [...parts.map((m) => names[m] ?? m), key].join(' + ');
}

/**
 * Controller combination that opens / closes the overlay: buttons joined with `+`, e.g. `guide`, `back+start`, same
 * format as src-tauri/src/overlay/pad_hotkey.rs
 */
export const OVERLAY_PAD_HOTKEY_KEY = 'fream_overlay_pad_hotkey';
export const DEFAULT_OVERLAY_PAD_HOTKEY = 'guide';
/**
 * Buttons a combination may use with their names, in the order of the stored text
 */
export const PAD_HOTKEY_BUTTONS: { id: string; labelKey: string }[] = [
    { id: 'a', labelKey: 'multiplayer.controller.btn_a' },
    { id: 'b', labelKey: 'multiplayer.controller.btn_b' },
    { id: 'x', labelKey: 'multiplayer.controller.btn_x' },
    { id: 'y', labelKey: 'multiplayer.controller.btn_y' },
    { id: 'l1', labelKey: 'multiplayer.controller.btn_l1' },
    { id: 'r1', labelKey: 'multiplayer.controller.btn_r1' },
    { id: 'l2', labelKey: 'multiplayer.controller.btn_l2' },
    { id: 'r2', labelKey: 'multiplayer.controller.btn_r2' },
    { id: 'back', labelKey: 'multiplayer.controller.btn_back' },
    { id: 'start', labelKey: 'multiplayer.controller.btn_start' },
    { id: 'guide', labelKey: 'multiplayer.controller.btn_guide' },
    { id: 'l3', labelKey: 'multiplayer.controller.btn_l3' },
    { id: 'r3', labelKey: 'multiplayer.controller.btn_r3' },
    { id: 'dpadUp', labelKey: 'multiplayer.controller.dpad_up' },
    { id: 'dpadDown', labelKey: 'multiplayer.controller.dpad_down' },
    { id: 'dpadLeft', labelKey: 'multiplayer.controller.dpad_left' },
    { id: 'dpadRight', labelKey: 'multiplayer.controller.dpad_right' }
];
/**
 * At most this many buttons at once, like the Rust side
 */
export const MAX_PAD_HOTKEY_BUTTONS = 4;

/**
 * While the overlay is open only Fream reads the controllers, the game gets no input, src-tauri/src/overlay/host.rs
 */
export const OVERLAY_PAD_EXCLUSIVE_KEY = 'fream_overlay_pad_exclusive';

/**
 * Saved setting "Controller only for the overlay", on by default
 * @return boolean
 */
export function overlayPadExclusive(): boolean {
    try {
        return localStorage.getItem(OVERLAY_PAD_EXCLUSIVE_KEY) !== 'false';
    } catch {
        return true;
    }
}

/**
 * Saved controller combination
 * @return string combination
 */
export function overlayPadHotkey(): string {
    try {
        return localStorage.getItem(OVERLAY_PAD_HOTKEY_KEY) || DEFAULT_OVERLAY_PAD_HOTKEY;
    } catch {
        return DEFAULT_OVERLAY_PAD_HOTKEY;
    }
}

/**
 * Pressed buttons as a combination in the stored order, sticks and unknown controls are left out
 * @param pressed: Iterable<string> pressed controls
 * @return string combination, empty when no button or too many
 */
export function padHotkeyFromButtons(pressed: Iterable<string>): string {
    const set = new Set(pressed);
    const buttons = PAD_HOTKEY_BUTTONS.map((b) => b.id).filter((id) => set.has(id));
    return buttons.length > 0 && buttons.length <= MAX_PAD_HOTKEY_BUTTONS ? buttons.join('+') : '';
}

/**
 * `back+start` -> `Back / Select + Start`, button names from i18n
 * @param hotkey: string combination
 * @param t: Function translation
 * @return string text
 */
export function formatPadHotkey(hotkey: string, t: (key: string) => string): string {
    return hotkey
        .split('+')
        .filter(Boolean)
        .map((id) => {
            const button = PAD_HOTKEY_BUTTONS.find((b) => b.id === id);
            return button ? t(button.labelKey) : id;
        })
        .join(' + ');
}

/**
 * Start page of the overlay browser
 * @return string URL
 */
export function browserHome(): string {
    try {
        const saved = localStorage.getItem(OVERLAY_BROWSER_HOME_KEY)?.trim();
        if (saved) return saved;
    } catch {
        // storage unavailable
    }
    return DEFAULT_BROWSER_HOME;
}

/**
 * Panel of the overlay
 */
export type OverlayPanel =
    | 'library'
    | 'catalog'
    | 'downloads'
    | 'profile'
    | 'settings'
    | 'chat'
    | 'multiplayer'
    | 'browser'
    /**
     * Overlay settings, statistics line, drawn by the overlay page itself
     */
    | 'hud'
    /**
     * Invite window of the game, opened by the game's invite dialog, not in the bar
     */
    | 'invite'
    /**
     * Overlay page of a plugin, its plugin.json declares "overlay".
     */
    | `plugin:${string}`;

/**
 * A Fream page shown inside a window of the in-game overlay
 */
export function isInOverlay(): boolean {
    try {
        return window.self !== window.top && !!window.top && window.top.location.pathname.startsWith('/overlay');
    } catch {
        return false;
    }
}

/**
 * From a page inside the overlay: open, or focus one of the overlay's windows instead of a new OS window
 */
export function openOverlayPanel(panel: OverlayPanel, options: { chatId?: string; url?: string } = {}) {
    window.top?.postMessage({ type: 'fream-overlay-open', panel, ...options }, window.location.origin);
}
