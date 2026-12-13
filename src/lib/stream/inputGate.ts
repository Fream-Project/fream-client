/**
 * Inputs the host allows
 */
export interface InputPermissions {
    controller: boolean;
    keyboard: boolean;
    mouse: boolean;
}

export type InputKind = keyof InputPermissions;

export const ALL_INPUTS: InputPermissions = { controller: true, keyboard: true, mouse: true };
export const NO_INPUTS: InputPermissions = { controller: false, keyboard: false, mouse: false };

/**
 * Rights and choices of the viewer
 */
export interface InputGateState {
    /**
     * Input sharing is on and not paused, menu / controller dialog closed
     */
    active: boolean;
    permissions: InputPermissions;
    local: InputPermissions;
    prefs: { keyboard: boolean; mouse: boolean };
    /**
     * Player slot of "keyboard + mouse as a controller", -1 = off
     */
    kbmControllerSlot: number;
}

/**
 * Inputs that are sent
 */
export interface EffectiveInputs {
    /**
     * Real controllers are forwarded, native, by Rust
     */
    controller: boolean;
    /**
     * Keys go to the host as keyboard
     */
    keyboard: boolean;
    /**
     * Mouse goes to the host as mouse
     */
    mouse: boolean;
    /**
     * Keyboard + mouse feed the controller slot
     */
    kbmController: boolean;
    /**
     * Key events are taken from the page, `preventDefault`.
     */
    captureKeyboard: boolean;
    /**
     * Mouse events are used, and in relative mode the pointer is locked on click
     */
    captureMouse: boolean;
}

/**
 * Inputs that are sent
 * @param s: InputGateState state
 * @return EffectiveInputs Inputs
 */
export function effectiveInputs(s: InputGateState): EffectiveInputs {
    /**
     * Helper Method: Input is active, allowed and chosen
     * @param k: InputKind input
     * @return true if on
     */
    const on = (k: InputKind) => s.active && s.permissions[k] && s.local[k];
    const controller = on('controller');
    const keyboard = on('keyboard') && s.prefs.keyboard;
    const mouse = on('mouse') && s.prefs.mouse;
    // Keyboard + mouse as a controller is controller input for the host, but it uses this device's keyboard and
    // mouse, so the viewer's local keyboard / mouse switches still count
    const kbmController = controller && s.kbmControllerSlot >= 0 && (s.local.keyboard || s.local.mouse);
    return {
        controller,
        keyboard,
        mouse,
        kbmController,
        captureKeyboard: keyboard || (kbmController && s.local.keyboard),
        captureMouse: mouse || (kbmController && s.local.mouse),
    };
}

/**
 * True if anything at all is sent to the host
 */
export function anyForwarded(e: EffectiveInputs): boolean {
    return e.controller || e.keyboard || e.mouse;
}

export type ViewerHotkey = 'menu' | InputKind;

/**
 * Viewer hotkeys: Ctrl+Shift+M opens the menu, Ctrl+Alt+M / K / C switch mouse, keyboard and controller
 * forwarding for this session. Matched by physical key, `code`, so the layout does not matter. AltGr is not
 * reported as Ctrl+Alt by WebKitGTK, so typing special characters never triggers them
 */
export function viewerHotkey(e: { code: string; ctrlKey: boolean; altKey: boolean; shiftKey: boolean; metaKey: boolean }): ViewerHotkey | null {
    if (e.metaKey) return null;
    if (e.ctrlKey && e.shiftKey && !e.altKey && e.code === 'KeyM') return 'menu';
    if (e.ctrlKey && e.altKey && !e.shiftKey) {
        if (e.code === 'KeyM') return 'mouse';
        if (e.code === 'KeyK') return 'keyboard';
        if (e.code === 'KeyC') return 'controller';
    }
    return null;
}

/**
 * Keeps only valid booleans, data from Rust events
 */
export function sanitizePermissions(v: unknown): InputPermissions {
    const o = (v && typeof v === 'object' ? v : {}) as Record<string, unknown>;
    return { controller: o.controller === true, keyboard: o.keyboard === true, mouse: o.mouse === true };
}
