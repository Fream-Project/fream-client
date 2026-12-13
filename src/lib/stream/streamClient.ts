import { writable, get } from 'svelte/store';
import { invoke } from '@tauri-apps/api/core';
import { streamInputPrefs } from '#lib/stream/inputPrefs.ts';
import { padConfig, kbmPlayerIndex, setNativePadForwarding } from '#lib/stream/padConfig.ts';
import { effectiveInputs, ALL_INPUTS, NO_INPUTS, type EffectiveInputs, type InputKind, type InputPermissions } from '#lib/stream/inputGate.ts';
import { BlackWatchdog, type RecoveryStep } from '#lib/stream/blackWatchdog.ts';

/**
 * This device showed H.264 only with the software decoder, see `BlackWatchdog`, new sessions start with it
 */
const SOFTWARE_DECODE_KEY = 'fream_stream_h264_software_v1';
/**
 * Flag of an H.264 frame whose source picture is black on the host, capture helper
 */
const FLAG_SOURCE_BLACK = 0x20;

/**
 * Control of the virtual pad
 */
export type FreamControlId =
    | 'a' | 'b' | 'x' | 'y' | 'l1' | 'r1' | 'l2' | 'r2'
    | 'back' | 'start' | 'guide' | 'l3' | 'r3'
    | 'dpadUp' | 'dpadDown' | 'dpadLeft' | 'dpadRight'
    | 'lsUp' | 'lsDown' | 'lsLeft' | 'lsRight'
    | 'rsUp' | 'rsDown' | 'rsLeft' | 'rsRight';

/**
 * Key, button or axis a control is bound to
 */
export type InputBindingSource =
    | { kind: 'key'; code: string }
    | { kind: 'mouse_button'; button: number }
    | { kind: 'mouse_wheel'; dir: 1 | -1 }
    | { kind: 'mouse_move'; axis: 'x' | 'y'; dir: 1 | -1 }
    | { kind: 'pad_button'; index: number }
    | { kind: 'pad_axis'; axis: number; dir: 1 | -1 };

/**
 * Bindings and deadzone of the viewer
 */
export interface ControllerProfile {
    bindings: Record<FreamControlId, InputBindingSource | null>;
    deadzone: number;
    mouseSensitivity: number;
}

/**
 * Bindings of "keyboard + mouse as a controller", real controllers are configured per device, see padConfig
 */
const BINDING_STORAGE_KEY = 'fream_kbm_controller_bindings_v5';

export const FREAM_CONTROL_GROUPS: { groupTitleKey: string; items: { id: FreamControlId; labelKey: string }[] }[] = [
    { groupTitleKey: 'multiplayer.controller.group_action', items: [{ id: 'a', labelKey: 'multiplayer.controller.btn_a' }, { id: 'b', labelKey: 'multiplayer.controller.btn_b' }, { id: 'x', labelKey: 'multiplayer.controller.btn_x' }, { id: 'y', labelKey: 'multiplayer.controller.btn_y' }] },
    { groupTitleKey: 'multiplayer.controller.group_shoulder', items: [{ id: 'l1', labelKey: 'multiplayer.controller.btn_l1' }, { id: 'r1', labelKey: 'multiplayer.controller.btn_r1' }, { id: 'l2', labelKey: 'multiplayer.controller.btn_l2' }, { id: 'r2', labelKey: 'multiplayer.controller.btn_r2' }] },
    { groupTitleKey: 'multiplayer.controller.group_dpad', items: [{ id: 'dpadUp', labelKey: 'multiplayer.controller.dpad_up' }, { id: 'dpadDown', labelKey: 'multiplayer.controller.dpad_down' }, { id: 'dpadLeft', labelKey: 'multiplayer.controller.dpad_left' }, { id: 'dpadRight', labelKey: 'multiplayer.controller.dpad_right' }] },
    { groupTitleKey: 'multiplayer.controller.group_lstick', items: [{ id: 'lsUp', labelKey: 'multiplayer.controller.ls_up' }, { id: 'lsDown', labelKey: 'multiplayer.controller.ls_down' }, { id: 'lsLeft', labelKey: 'multiplayer.controller.ls_left' }, { id: 'lsRight', labelKey: 'multiplayer.controller.ls_right' }, { id: 'l3', labelKey: 'multiplayer.controller.btn_l3' }] },
    { groupTitleKey: 'multiplayer.controller.group_rstick', items: [{ id: 'rsUp', labelKey: 'multiplayer.controller.rs_up' }, { id: 'rsDown', labelKey: 'multiplayer.controller.rs_down' }, { id: 'rsLeft', labelKey: 'multiplayer.controller.rs_left' }, { id: 'rsRight', labelKey: 'multiplayer.controller.rs_right' }, { id: 'r3', labelKey: 'multiplayer.controller.btn_r3' }] },
    { groupTitleKey: 'multiplayer.controller.group_menu', items: [{ id: 'back', labelKey: 'multiplayer.controller.btn_back' }, { id: 'start', labelKey: 'multiplayer.controller.btn_start' }, { id: 'guide', labelKey: 'multiplayer.controller.btn_guide' }] }
];

/**
 * Standard pad layout
 * @return Record Binding per control
 */
export function createDefaultGamepadBindings(): Record<FreamControlId, InputBindingSource | null> {
    return {
        a: { kind: 'pad_button', index: 0 }, b: { kind: 'pad_button', index: 1 }, x: { kind: 'pad_button', index: 2 }, y: { kind: 'pad_button', index: 3 },
        l1: { kind: 'pad_button', index: 4 }, r1: { kind: 'pad_button', index: 5 }, l2: { kind: 'pad_button', index: 6 }, r2: { kind: 'pad_button', index: 7 },
        back: { kind: 'pad_button', index: 8 }, start: { kind: 'pad_button', index: 9 }, l3: { kind: 'pad_button', index: 10 }, r3: { kind: 'pad_button', index: 11 },
        dpadUp: { kind: 'pad_button', index: 12 }, dpadDown: { kind: 'pad_button', index: 13 }, dpadLeft: { kind: 'pad_button', index: 14 }, dpadRight: { kind: 'pad_button', index: 15 }, guide: { kind: 'pad_button', index: 16 },
        lsLeft: { kind: 'pad_axis', axis: 0, dir: -1 }, lsRight: { kind: 'pad_axis', axis: 0, dir: 1 }, lsUp: { kind: 'pad_axis', axis: 1, dir: -1 }, lsDown: { kind: 'pad_axis', axis: 1, dir: 1 },
        rsLeft: { kind: 'pad_axis', axis: 2, dir: -1 }, rsRight: { kind: 'pad_axis', axis: 2, dir: 1 }, rsUp: { kind: 'pad_axis', axis: 3, dir: -1 }, rsDown: { kind: 'pad_axis', axis: 3, dir: 1 }
    };
}

/**
 * Keyboard and mouse layout
 * @return Record Binding per control
 */
export function createKeyboardMouseBindings(): Record<FreamControlId, InputBindingSource | null> {
    return {
        a: { kind: 'key', code: 'Space' }, b: { kind: 'key', code: 'ControlLeft' }, x: { kind: 'key', code: 'KeyE' }, y: { kind: 'key', code: 'KeyR' },
        l1: { kind: 'key', code: 'ShiftLeft' }, r1: { kind: 'key', code: 'KeyF' }, l2: { kind: 'mouse_button', button: 2 }, r2: { kind: 'mouse_button', button: 0 },
        back: { kind: 'key', code: 'Tab' }, start: { kind: 'key', code: 'Enter' }, guide: { kind: 'key', code: 'Home' }, l3: { kind: 'key', code: 'KeyC' }, r3: { kind: 'mouse_button', button: 1 },
        dpadUp: { kind: 'key', code: 'ArrowUp' }, dpadDown: { kind: 'key', code: 'ArrowDown' }, dpadLeft: { kind: 'key', code: 'ArrowLeft' }, dpadRight: { kind: 'key', code: 'ArrowRight' },
        lsUp: { kind: 'key', code: 'KeyW' }, lsDown: { kind: 'key', code: 'KeyS' }, lsLeft: { kind: 'key', code: 'KeyA' }, lsRight: { kind: 'key', code: 'KeyD' },
        rsLeft: { kind: 'mouse_move', axis: 'x', dir: -1 }, rsRight: { kind: 'mouse_move', axis: 'x', dir: 1 }, rsUp: { kind: 'mouse_move', axis: 'y', dir: -1 }, rsDown: { kind: 'mouse_move', axis: 'y', dir: 1 }
    };
}

/**
 * Layout without bindings
 * @return Record null per control
 */
export function createEmptyBindings(): Record<FreamControlId, InputBindingSource | null> {
    return {
        a: null, b: null, x: null, y: null, l1: null, r1: null, l2: null, r2: null,
        back: null, start: null, guide: null, l3: null, r3: null,
        dpadUp: null, dpadDown: null, dpadLeft: null, dpadRight: null,
        lsUp: null, lsDown: null, lsLeft: null, lsRight: null,
        rsUp: null, rsDown: null, rsLeft: null, rsRight: null
    };
}

export const controllerProfile = writable<ControllerProfile>({
    bindings: createKeyboardMouseBindings(),
    deadzone: 0.18,
    mouseSensitivity: 1.0
});

/**
 * Loads the saved profile into the store
 */
export function loadControllerProfile() {
    try {
        const raw = localStorage.getItem(BINDING_STORAGE_KEY);
        if (!raw) return;
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed === 'object' && parsed.bindings) {
            controllerProfile.set({
                bindings: { ...createKeyboardMouseBindings(), ...parsed.bindings },
                deadzone: typeof parsed.deadzone === 'number' ? parsed.deadzone : 0.18,
                mouseSensitivity: typeof parsed.mouseSensitivity === 'number' ? parsed.mouseSensitivity : 1.0
            });
        }
    } catch {}
}

/**
 * Saves a profile
 * @param profile: ControllerProfile profile
 */
export function saveControllerProfile(profile: ControllerProfile) {
    try {
        localStorage.setItem(BINDING_STORAGE_KEY, JSON.stringify(profile));
    } catch {}
}

/**
 * Shown name of a binding
 * @param src: InputBindingSource | null binding
 * @param t: (key: string) => string translate function
 * @return string Text
 */
export function formatBindingSource(src: InputBindingSource | null, t: (key: string) => string): string {
    if (!src) return t('multiplayer.controller.not_bound');
    switch (src.kind) {
        case 'key':
            return `${t('multiplayer.controller.key')}: ${src.code.replace(/^Key|Digit/, '')}`;
        case 'mouse_button':
            if (src.button === 0) return t('multiplayer.controller.mouse_l');
            if (src.button === 1) return t('multiplayer.controller.mouse_m');
            if (src.button === 2) return t('multiplayer.controller.mouse_r');
            return `${t('multiplayer.controller.mouse_btn')} ${src.button}`;
        case 'mouse_wheel':
            return src.dir > 0 ? t('multiplayer.controller.mouse_wheel_up') : t('multiplayer.controller.mouse_wheel_down');
        case 'mouse_move':
            if (src.axis === 'x') return src.dir > 0 ? t('multiplayer.controller.mouse_x_pos') : t('multiplayer.controller.mouse_x_neg');
            return src.dir > 0 ? t('multiplayer.controller.mouse_y_pos') : t('multiplayer.controller.mouse_y_neg');
        case 'pad_button':
            return `${t('multiplayer.controller.pad_btn')} ${src.index}`;
        case 'pad_axis':
            return `${t('multiplayer.controller.pad_axis')} ${src.axis} (${src.dir > 0 ? '+' : '-'})`;
    }
}

/**
 * Value of a control from pad, keys and mouse
 * @param src: InputBindingSource | null binding
 * @param pad: Gamepad | null | undefined pad
 * @param heldKeys: Set<string> held keys
 * @param heldMouseButtons: number button bits
 * @param dx: number mouse x
 * @param dy: number mouse y
 * @param wheel: number wheel
 * @param profile: ControllerProfile profile with deadzone
 * @return 0 to 1, axes -1 to 1
 */
export function evaluateControlBinding(
    src: InputBindingSource | null,
    pad: Gamepad | null | undefined,
    heldKeys: Set<string>,
    heldMouseButtons: number,
    dx: number,
    dy: number,
    wheel: number,
    profile: ControllerProfile
): number {
    if (!src) return 0;
    const dz = profile.deadzone;
    switch (src.kind) {
        case 'key':
            return heldKeys.has(src.code) ? 1.0 : 0.0;
        case 'mouse_button':
            return (heldMouseButtons & (1 << src.button)) !== 0 ? 1.0 : 0.0;
        case 'mouse_wheel':
            if (src.dir > 0 && wheel > 0) return 1.0;
            if (src.dir < 0 && wheel < 0) return 1.0;
            return 0.0;
        case 'mouse_move': {
            const delta = src.axis === 'x' ? dx : dy;
            const scaled = (delta * src.dir * profile.mouseSensitivity) / 18.0;
            return Math.max(0, Math.min(1.0, scaled));
        }
        case 'pad_button': {
            if (!pad || !pad.buttons[src.index]) return 0;
            const btn = pad.buttons[src.index];
            if (typeof btn.value === 'number' && btn.value > 0.05) return Math.min(1.0, btn.value);
            return btn.pressed ? 1.0 : 0.0;
        }
        case 'pad_axis': {
            if (!pad || pad.axes[src.axis] === undefined) return 0;
            const raw = (pad.axes[src.axis] ?? 0) * src.dir;
            if (raw <= dz) return 0;
            return Math.min(1.0, (raw - dz) / (1.0 - dz));
        }
    }
}

/**
 * Viewer side of a stream, frames, decoder and input
 */
export class StreamClientSession {
    public watchingPeerId: string;
    private wsPort: number;
    private ws: WebSocket | null = null;
    private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
    /**
     * Asks the host for a picture until the first one is shown, see `startPictureRequests`.
     */
    private pictureRequestTimer: ReturnType<typeof setInterval> | null = null;
    private inputLoopTimer: ReturnType<typeof setInterval> | null = null;

    public activeBlobUrl = writable<string | null>(null);
    public isDecoding = false;
    public pendingBlob: Blob | null = null;
    public hasRemoteFrame = writable(false);

    // Diagnostics, shown in StreamViewer while "Warte auf Videobild" is displayed
    public wsConnected = writable(false);
    public receivedPacketCount = writable(0);
    public wrongSenderPacketCount = writable(0);

    /**
     * frameW/frameH = resolution of the frames actually received, what the host transmits
     */
    public telemetry = writable({ totalMs: 0, netMs: 0, burstMs: 0, decodeMs: 0, fps: 0, frameKb: 0, frameW: 0, frameH: 0 });
    private decodeStartTime = 0;
    private fpsFrameCount = 0;
    private fpsLastTick = performance.now();

    /**
     * While the viewer menu is open, nothing is forwarded to the host
     */
    public inputsPaused = writable(false);

    /**
     * Codec of the frames currently shown: `jpeg` -> <img>, `h264` -> canvas
     */
    public renderCodec = writable<'jpeg' | 'h264' | null>(null);
    /**
     * Set when H.264 cannot be decoded on this device, WebCodecs missing or decoding keeps failing
     */
    public h264Failed = writable(false);
    private decoder: VideoDecoder | null = null;
    private decoderDescription: Uint8Array | null = null;
    private canvas: HTMLCanvasElement | null = null;
    private canvasCtx: CanvasRenderingContext2D | null = null;
    private h264WaitingForKey = true;
    private lastH264FrameId = 0;
    private lastKeyframeRequest = 0;
    private h264Timestamp = 0;
    /**
     * Decode start time and the host's "source is black" flag per frame, by decoder timestamp
     */
    private h264DecodeStarts = new Map<number, { at: number; hostBlack: boolean }>();
    private h264ErrorsWithoutOutput = 0;
    /**
     * WebCodecs decoder preference, `prefer-software` after hardware decoding failed or stayed black
     */
    private hwAcceleration: HardwareAcceleration = 'no-preference';
    private watchdog: BlackWatchdog;
    /**
     * Small canvas the shown picture is sampled into, black detection
     */
    private sampleCanvas: HTMLCanvasElement | null = null;

    public sharingInputs = writable(false);
    /**
     * What the host accepts from this viewer, Remote Play: everything, call: announced by the streamer
     */
    public permissions = writable<InputPermissions>({ ...NO_INPUTS });
    /**
     * This viewer's own switches for the session, hotkeys Ctrl+Alt+M / K / C, menu
     */
    public localInputs = writable<InputPermissions>({ ...ALL_INPUTS });
    /**
     * Native controller forwarding currently requested from Rust, avoids repeated calls
     */
    private padForwardingOn = false;
    public heldKeys = new Set<string>();
    public heldMouseButtons = 0;
    public pendingMouseDx = 0;
    public pendingMouseDy = 0;
    public pendingMouseWheel = 0;
    /**
     * Remote Play: absolute cursor position, 0..1 of the picture each, the host's picture contains no cursor,
     * so the viewer shows its own one and sends where it is, unless the mouse is captured
     */
    public pendingMouseAbs: { x: number; y: number } | null = null;
    /**
     * Set by `stop()`: a stopped session must never reconnect, it would keep a WebSocket open forever
     */
    private stopped = false;

    private textDecoder = new TextDecoder();
    private textEncoder = new TextEncoder();
    private encodedPeerId: Uint8Array;
    /**
     * Keyboard + mouse as a controller: player slot it was last sent as, and its last state
     */
    private kbmPadSlot = -1;
    private kbmPadSig = '';
    private kbmPadTime = 0;
    private lastKbmSig = '';
    private lastKbmTime = 0;

    /**
     * Remote Play session log, null = not logged
     */
    private logEvent: ((line: string) => void) | null;
    /**
     * Called when the H.264 decoder falls behind, queue full, feeds the automatic quality
     */
    onDecoderLag: (() => void) | null = null;
    /**
     * Display stall detection: last time a frame was shown, frames received since then
     */
    private lastShownAt = 0;
    private receivedSinceShown = 0;
    /**
     * H.264 frames handed to the decoder since a picture was last shown, frozen decoder detection
     */
    private fedSinceShown = 0;
    private stallTimer: ReturnType<typeof setInterval> | null = null;

    /**
     * The decoder cannot show H.264 here at all: the caller asks the host for MJPEG
     */
    public h264Unusable = writable(false);

    constructor(watchingPeerId: string, wsPort: number, logEvent: ((line: string) => void) | null = null, remotePlay = false) {
        this.watchingPeerId = watchingPeerId;
        this.wsPort = wsPort;
        this.logEvent = logEvent;
        this.encodedPeerId = this.textEncoder.encode(watchingPeerId);
        if (remotePlay) this.permissions.set({ ...ALL_INPUTS });
        try {
            if (localStorage.getItem(SOFTWARE_DECODE_KEY) === '1') this.hwAcceleration = 'prefer-software';
        } catch {}
        this.watchdog = new BlackWatchdog({}, this.hwAcceleration === 'prefer-software');
        loadControllerProfile();
    }

    /**
     * What is forwarded and captured right now, see `inputGate.ts`.
     * @return EffectiveInputs
     */
    public effective(): EffectiveInputs {
        return effectiveInputs({
            active: get(this.sharingInputs) && !get(this.inputsPaused),
            permissions: get(this.permissions),
            local: get(this.localInputs),
            prefs: get(streamInputPrefs),
            kbmControllerSlot: kbmPlayerIndex(get(padConfig)),
        });
    }

    /**
     * New permissions from the host: whatever is no longer accepted is released right away
     * @param p: InputPermissions
     */
    public setPermissions(p: InputPermissions) {
        const before = get(this.permissions);
        if (before.controller === p.controller && before.keyboard === p.keyboard && before.mouse === p.mouse) return;
        this.permissions.set({ ...p });
        this.logEvent?.(`input: host accepts controller=${p.controller} keyboard=${p.keyboard} mouse=${p.mouse}`);
        this.releaseNotForwarded();
    }

    /**
     * Hotkey / menu: switches one of this viewer's devices for the session, returns the new state
     * @param kind: InputKind
     * @return boolean
     */
    public toggleLocal(kind: InputKind): boolean {
        const now = get(this.localInputs);
        const on = !now[kind];
        this.localInputs.set({ ...now, [kind]: on });
        this.logEvent?.(`input: ${kind} ${on ? 'on' : 'off'} (viewer switch)`);
        this.releaseNotForwarded();
        return on;
    }

    /**
     * Releases every device that is not forwarded any more, host revoked it, viewer switched it off: nothing
     * stays pressed on the host, the mouse is no longer locked, controllers stop
     */
    public releaseNotForwarded() {
        const eff = this.effective();
        if (!eff.captureKeyboard) this.heldKeys.clear();
        if (!eff.captureMouse) {
            this.heldMouseButtons = 0;
            this.pendingMouseDx = 0;
            this.pendingMouseDy = 0;
            this.pendingMouseWheel = 0;
            this.pendingMouseAbs = null;
            if (typeof document !== 'undefined' && document.pointerLockElement) {
                try { document.exitPointerLock(); } catch {}
            }
        }
        if (!eff.kbmController) this.releaseKbmPad();
        this.applyPadForwarding();
        if (get(this.sharingInputs)) {
            const keys = eff.keyboard ? Array.from(this.heldKeys) : [];
            this.sendBinaryKbmInput(0, 0, 0, eff.mouse ? this.heldMouseButtons : 0, keys);
            this.lastKbmSig = '';
        }
    }

    /**
     * Helper Method: Native controller forwarding, Rust on exactly while controllers are forwarded
     */
    private applyPadForwarding() {
        const want = this.effective().controller;
        if (want === this.padForwardingOn) return;
        this.padForwardingOn = want;
        setNativePadForwarding(want ? this.watchingPeerId : null);
    }

    /**
     * Connects and starts the input loop
     */
    public start() {
        this.stopped = false;
        this.connectWs();
        if (!this.stallTimer) this.stallTimer = setInterval(() => this.checkFrozen(), 1000);
    }

    /**
     * Helper Method: Decoder is fed but shows nothing for 3 s, frozen or black
     * Same recovery steps as a black picture, frames dropped while waiting for a keyframe do not count
     * those are a network or host matter and handled by the keyframe requests
     */
    private checkFrozen() {
        if (this.stopped || get(this.renderCodec) !== 'h264' || get(this.h264Unusable)) return;
        const now = performance.now();
        const since = this.lastShownAt > 0 ? now - this.lastShownAt : 0;
        if (this.fedSinceShown < 3 || since < 3000) return;
        const step = this.watchdog.onStall(now);
        if (!step) return;
        this.logEvent?.(`picture frozen: ${this.fedSinceShown} frame(s) decoded in ${since.toFixed(0)} ms without one shown`);
        this.recover(step, 'frozen');
    }

    /**
     * Reconnects to a new frame port
     * @param newPort: number
     */
    public updateWsPort(newPort: number) {
        if (newPort > 0 && newPort !== this.wsPort) {
            this.wsPort = newPort;
            this.connectWs();
        }
    }

    /**
     * Closes socket, decoder and input
     */
    public stop() {
        this.stopped = true;
        if (this.reconnectTimer) clearTimeout(this.reconnectTimer);
        if (this.stallTimer) clearInterval(this.stallTimer);
        this.stallTimer = null;
        this.stopPictureRequests();
        this.stopInputSharing();
        if (this.ws) {
            try { this.ws.close(); } catch {}
            this.ws = null;
        }
        const currentUrl = get(this.activeBlobUrl);
        if (currentUrl) URL.revokeObjectURL(currentUrl);
        this.closeH264Decoder();
    }

    /**
     * Canvas the H.264 frames are drawn onto
     * @param canvas: HTMLCanvasElement | null
     */
    public attachCanvas(canvas: HTMLCanvasElement | null) {
        this.canvas = canvas;
        this.canvasCtx = canvas ? (canvas.getContext('2d', { alpha: false }) as CanvasRenderingContext2D | null) : null;
    }

    /**
     * Helper Method: Called whenever a frame was actually shown, a long gap is logged with how many frames ARRIVED in the
     * meantime: many = this device could not display them, decoder, ~0 = nothing came, network/host, that side is logged
     * by Rust as `[RP-STALL]`
     */
    private markShown() {
        const now = performance.now();
        if (this.lastShownAt > 0 && this.logEvent) {
            const gap = now - this.lastShownAt;
            if (gap >= 200) {
                const queue = this.decoder && this.decoder.state !== 'closed' ? this.decoder.decodeQueueSize : 0;
                this.logEvent(`render stall: ${gap.toFixed(0)} ms without a displayed frame, ${this.receivedSinceShown} frame(s) arrived meanwhile (codec ${get(this.renderCodec)}, decode queue ${queue})`);
            }
        }
        this.lastShownAt = now;
        this.receivedSinceShown = 0;
        this.fedSinceShown = 0;
    }

    /**
     * Helper Method: Asks the host for a keyframe
     */
    private requestKeyframe() {
        const now = performance.now();
        if (now - this.lastKeyframeRequest < 200) return;
        this.lastKeyframeRequest = now;
        invoke('send_remote_keyframe_request', { targetUserId: this.watchingPeerId }).catch(() => {});
    }

    /**
     * Helper Method: Asks for a picture once a second until the first frame is shown
     * The host only sends on change, a static picture like a launcher would never arrive
     * The host sends its last picture again, H.264 as a keyframe
     */
    private startPictureRequests() {
        this.stopPictureRequests();
        if (get(this.hasRemoteFrame)) return;
        this.requestKeyframe();
        this.pictureRequestTimer = setInterval(() => {
            if (get(this.hasRemoteFrame) || this.stopped) {
                this.stopPictureRequests();
                return;
            }
            this.requestKeyframe();
        }, 1000);
    }

    /**
     * Helper Method: Stops asking for pictures
     */
    private stopPictureRequests() {
        if (this.pictureRequestTimer) clearInterval(this.pictureRequestTimer);
        this.pictureRequestTimer = null;
    }

    /**
     * Helper Method: Closes the H.264 decoder
     */
    private closeH264Decoder() {
        if (this.decoder) {
            try { if (this.decoder.state !== 'closed') this.decoder.close(); } catch {}
        }
        this.decoder = null;
        this.decoderDescription = null;
        this.h264WaitingForKey = true;
        this.h264DecodeStarts.clear();
    }

    /**
     * Helper Method: Creates the H.264 decoder
     * @param description: Uint8Array
     * @return boolean
     */
    private createH264Decoder(description: Uint8Array): boolean {
        this.closeH264Decoder();
        if (typeof VideoDecoder === 'undefined' || typeof EncodedVideoChunk === 'undefined') {
            this.h264Failed.set(true);
            return false;
        }
        try {
            const dec = new VideoDecoder({
                output: (frame) => this.onH264Frame(frame),
                error: (e) => {
                    console.warn('[stream] H.264 decoder error:', e);
                    this.logEvent?.(`h264: decoder error (${this.hwAcceleration}): ${e}`);
                    this.h264ErrorsWithoutOutput++;
                    if (this.h264ErrorsWithoutOutput >= 3) {
                        // Hardware decoding keeps failing: try the software decoder before giving up on H.264
                        if (this.hwAcceleration !== 'prefer-software') this.useSoftwareDecoder('decoder errors');
                        else this.giveUpH264('decoder errors with the software decoder');
                    }
                    this.closeH264Decoder();
                    this.requestKeyframe();
                }
            });
            // AVC + `description`, avcC: the only form WebKitGTK's WebCodecs decodes reliably, host matches
            dec.configure({ codec: 'avc1.42E02A', optimizeForLatency: true, description, hardwareAcceleration: this.hwAcceleration });
            this.decoder = dec;
            this.decoderDescription = description;
            return true;
        } catch (e) {
            console.warn('[stream] H.264 decoder unavailable:', e);
            this.h264Failed.set(true);
            return false;
        }
    }

    /**
     * Helper Method: From now on, and in later sessions on this device H.264 is decoded without hardware acceleration
     * @param reason: string
     */
    private useSoftwareDecoder(reason: string) {
        if (this.hwAcceleration === 'prefer-software') return;
        this.hwAcceleration = 'prefer-software';
        this.h264ErrorsWithoutOutput = 0;
        try { localStorage.setItem(SOFTWARE_DECODE_KEY, '1'); } catch {}
        this.logEvent?.(`h264: switching to the software decoder (${reason})`);
    }

    /**
     * Helper Method: H.264 cannot be shown on this device: the viewer asks the host for MJPEG
     * @param reason: string
     */
    private giveUpH264(reason: string) {
        if (get(this.h264Unusable)) return;
        this.logEvent?.(`h264: cannot be shown on this device (${reason}), asking the host for MJPEG`);
        this.h264Unusable.set(true);
        this.h264Failed.set(true);
    }

    /**
     * Helper Method: Next recovery step when the picture fails
     * @param step: RecoveryStep
     * @param cause: 'black' | 'frozen'
     */
    private recover(step: RecoveryStep, cause: 'black' | 'frozen' = 'black') {
        const why = cause === 'black' ? 'picture stays black' : 'picture stays frozen';
        this.logEvent?.(cause === 'black'
            ? `picture: black here although the host's picture is not black, recovery step ${step}`
            : `picture: decoder shows nothing, recovery step ${step}`);
        if (step === 'codec-fallback') {
            this.giveUpH264(why);
            return;
        }
        if (step === 'software-decoder') this.useSoftwareDecoder(why);
        this.closeH264Decoder();
        this.requestKeyframe();
    }

    /**
     * Helper Method: Brightest colour channel of the shown H.264 picture, sampled at 160 x 90, null if unreadable
     * @return number | null
     */
    private measureShown(): number | null {
        const src = this.canvas;
        if (!src || src.width === 0 || src.height === 0) return null;
        try {
            if (!this.sampleCanvas) {
                this.sampleCanvas = document.createElement('canvas');
                this.sampleCanvas.width = 160;
                this.sampleCanvas.height = 90;
            }
            const ctx = this.sampleCanvas.getContext('2d', { willReadFrequently: true });
            if (!ctx) return null;
            ctx.drawImage(src, 0, 0, 160, 90);
            const d = ctx.getImageData(0, 0, 160, 90).data;
            let max = 0;
            for (let i = 0; i < d.length; i += 4) {
                const v = d[i] > d[i + 1] ? (d[i] > d[i + 2] ? d[i] : d[i + 2]) : (d[i + 1] > d[i + 2] ? d[i + 1] : d[i + 2]);
                if (v > max) max = v;
            }
            return max;
        } catch {
            return null;
        }
    }

    /**
     * Helper Method: Decodes an H.264 frame
     * @param frameId: number
     * @param flags: number
     * @param payload: Uint8Array
     */
    private handleH264Frame(frameId: number, flags: number, payload: Uint8Array) {
        if (get(this.h264Failed)) return;
        const isKey = (flags & 0x10) !== 0;
        let data = payload;
        let description: Uint8Array | null = null;
        if ((flags & 0x40) !== 0 && payload.byteLength > 2) {
            const len = (payload[0] << 8) | payload[1];
            if (2 + len > payload.byteLength) return;
            description = payload.slice(2, 2 + len);
            data = payload.subarray(2 + len);
        }
        if (isKey && description) {
            const same = this.decoder && this.decoder.state !== 'closed' && this.decoderDescription
                && this.decoderDescription.byteLength === description.byteLength
                && this.decoderDescription.every((b, i) => b === description![i]);
            if (!same && !this.createH264Decoder(description)) return;
        }
        const dec = this.decoder;
        if (!dec || dec.state === 'closed') {
            this.lastH264FrameId = frameId;
            this.requestKeyframe();
            return;
        }
        // H.264 frames depend on their predecessors: after a gap, lost frame or while the decoder lags,
        // drop until the next keyframe instead of showing garbage / building up delay
        if (!isKey) {
            const gap = this.lastH264FrameId !== 0 && frameId !== ((this.lastH264FrameId + 1) >>> 0);
            if (this.h264WaitingForKey || gap || dec.decodeQueueSize > 4) {
                if (!this.h264WaitingForKey) {
                    this.logEvent?.(`h264: ${gap ? `frame gap (${this.lastH264FrameId} -> ${frameId})` : `decoder lagging (queue ${dec.decodeQueueSize})`}, waiting for a keyframe`);
                    if (!gap) this.onDecoderLag?.();
                }
                this.h264WaitingForKey = true;
                this.lastH264FrameId = frameId;
                this.requestKeyframe();
                return;
            }
        }
        this.h264WaitingForKey = false;
        this.lastH264FrameId = frameId;
        this.h264Timestamp += 16_667;
        const ts = this.h264Timestamp;
        this.h264DecodeStarts.set(ts, { at: performance.now(), hostBlack: (flags & FLAG_SOURCE_BLACK) !== 0 });
        if (this.h264DecodeStarts.size > 120) this.h264DecodeStarts.clear();
        try {
            this.fedSinceShown++;
            dec.decode(new EncodedVideoChunk({ type: isKey ? 'key' : 'delta', timestamp: ts, data }));
        } catch (e) {
            console.warn('[stream] H.264 decode() failed:', e);
            this.closeH264Decoder();
            this.requestKeyframe();
        }
    }

    /**
     * Helper Method: Draws a decoded frame
     * @param frame: VideoFrame
     */
    private onH264Frame(frame: VideoFrame) {
        try {
            const started = this.h264DecodeStarts.get(frame.timestamp);
            this.h264DecodeStarts.delete(frame.timestamp);
            const canvas = this.canvas;
            const ctx = this.canvasCtx;
            if (canvas && ctx) {
                if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
                    const w = frame.displayWidth, h = frame.displayHeight;
                    this.telemetry.update(t => { t.frameW = w; t.frameH = h; return t; });
                    canvas.width = frame.displayWidth;
                    canvas.height = frame.displayHeight;
                }
                ctx.drawImage(frame, 0, 0, canvas.width, canvas.height);
            }
            this.markShown();
            this.hasRemoteFrame.set(true);
            this.h264ErrorsWithoutOutput = 0;
            const step = this.watchdog.onFrameShown(performance.now(), started?.hostBlack ?? false, () => this.measureShown());
            if (step) this.recover(step);
            if (started !== undefined) {
                const decMs = Math.max(0.2, performance.now() - started.at);
                this.telemetry.update(t => {
                    t.decodeMs = t.decodeMs === 0 ? decMs : (t.decodeMs * 0.75 + decMs * 0.25);
                    t.totalMs = t.netMs + t.burstMs + t.decodeMs + 3.0;
                    return t;
                });
            }
        } finally {
            frame.close();
        }
    }

    /**
     * Helper Method: Connects to the local frame socket
     */
    private connectWs() {
        if (this.stopped || !this.wsPort || this.wsPort <= 0) return;
        if (this.ws && (this.ws.readyState === WebSocket.OPEN || this.ws.readyState === WebSocket.CONNECTING)) return;
        try {
            this.ws = new WebSocket(`ws://127.0.0.1:${this.wsPort}`);
            this.ws.binaryType = 'arraybuffer';

            this.ws.onopen = () => {
                this.wsConnected.set(true);
                this.startPictureRequests();
            };

            this.ws.onmessage = (ev) => {
                if (!(ev.data instanceof ArrayBuffer)) return;
                const buf = ev.data;
                if (buf.byteLength <= 20) return;

                const view = new DataView(buf);
                const netUs = view.getUint32(4, false);
                const burstUs = view.getUint32(8, false);
                const senderLen = view.getUint16(14, false);

                if (20 + senderLen >= buf.byteLength) return;
                const senderId = this.textDecoder.decode(new Uint8Array(buf, 20, senderLen));
                this.receivedPacketCount.update((n) => n + 1);
                this.receivedSinceShown++;
                if (senderId !== this.watchingPeerId) {
                    this.wrongSenderPacketCount.update((n) => n + 1);
                    return;
                }

                const jpegBytes = new Uint8Array(buf, 20 + senderLen);

                const netMs = netUs / 1000.0;
                const burstMs = burstUs / 1000.0;

                this.telemetry.update(t => {
                    t.netMs = t.netMs === 0 ? netMs : (t.netMs * 0.8 + netMs * 0.2);
                    t.burstMs = t.burstMs === 0 ? burstMs : (t.burstMs * 0.75 + burstMs * 0.25);
                    t.frameKb = Math.round(jpegBytes.byteLength / 1024);
                    return t;
                });

                this.fpsFrameCount++;
                const now = performance.now();
                const elapsed = now - this.fpsLastTick;
                if (elapsed >= 500) {
                    this.telemetry.update(t => {
                        t.fps = Math.round((this.fpsFrameCount * 1000) / elapsed);
                        return t;
                    });
                    this.fpsFrameCount = 0;
                    this.fpsLastTick = now;
                }

                // Header bytes 16..20: 0 = JPEG, unchanged path below, low nibble 1 = optional H.264
                const frameFlags = view.getUint32(16, false);
                if ((frameFlags & 0x0f) === 1) {
                    if (get(this.renderCodec) !== 'h264') {
                        // Host went back to H.264 after this device could not show it, one more try
                        // with the software decoder, the watchdog guards it again
                        if (get(this.renderCodec) === 'jpeg' && get(this.h264Unusable)) {
                            this.logEvent?.('h264: host switched back to H.264, trying again with the software decoder');
                            this.h264Unusable.set(false);
                            this.h264Failed.set(false);
                            this.h264ErrorsWithoutOutput = 0;
                            this.watchdog = new BlackWatchdog({}, this.hwAcceleration === 'prefer-software');
                        }
                        this.renderCodec.set('h264');
                    }
                    this.handleH264Frame(view.getUint32(0, false), frameFlags, jpegBytes);
                    return;
                }
                if (get(this.renderCodec) !== 'jpeg') this.renderCodec.set('jpeg');

                const blob = new Blob([jpegBytes], { type: 'image/jpeg' });
                if (!this.isDecoding) {
                    this.displayNextBlob(blob);
                } else {
                    this.pendingBlob = blob;
                }
            };

            this.ws.onclose = () => {
                this.stopPictureRequests();
                this.ws = null;
                this.wsConnected.set(false);
                if (!this.stopped) this.reconnectTimer = setTimeout(() => this.connectWs(), 400);
            };
        } catch {}
    }

    /**
     * Shows a JPEG frame
     * @param blob: Blob
     */
    public displayNextBlob(blob: Blob) {
        const prevUrl = get(this.activeBlobUrl);
        this.isDecoding = true;
        this.decodeStartTime = performance.now();
        this.activeBlobUrl.set(URL.createObjectURL(blob));
        if (prevUrl) {
            setTimeout(() => URL.revokeObjectURL(prevUrl), 60);
        }
    }

    /**
     * Counts a shown frame, checks for black
     * @param img: HTMLImageElement | null
     */
    public onFrameRendered(img?: HTMLImageElement | null) {
        if (img) {
            this.markShown();
            // Only a picture that was really shown counts, a stream that never decodes keeps the waiting screen with
            // its diagnostics instead of a black area
            this.hasRemoteFrame.set(true);
        }
        const decMs = Math.max(0.2, performance.now() - this.decodeStartTime);
        const w = img?.naturalWidth ?? 0, h = img?.naturalHeight ?? 0;
        this.telemetry.update(t => {
            if (w > 0 && h > 0) { t.frameW = w; t.frameH = h; }
            t.decodeMs = t.decodeMs === 0 ? decMs : (t.decodeMs * 0.75 + decMs * 0.25);
            t.totalMs = t.netMs + t.burstMs + t.decodeMs + 3.0;
            return t;
        });

        if (this.pendingBlob) {
            const next = this.pendingBlob;
            this.pendingBlob = null;
            this.displayNextBlob(next);
        } else {
            this.isDecoding = false;
        }
    }

    /**
     * Viewer menu open -> pause forwarding: release the mouse, pointer lock, forget held keys/buttons and
     * send ONE neutral state so nothing stays pressed on the host, closing the menu resumes forwarding
     * @param paused: boolean
     */
    public setInputsPaused(paused: boolean) {
        if (get(this.inputsPaused) === paused) return;
        this.inputsPaused.set(paused);
        this.logEvent?.(`input: forwarding ${paused ? 'paused (menu open)' : 'resumed'}`);
        this.heldKeys.clear();
        this.heldMouseButtons = 0;
        this.pendingMouseDx = 0;
        this.pendingMouseDy = 0;
        this.pendingMouseWheel = 0;
        if (paused) {
            if (document.pointerLockElement) {
                try { document.exitPointerLock(); } catch {}
            }
            if (get(this.sharingInputs)) {
                // Controllers are forwarded by Rust: stopping releases everything it pressed on the host
                this.applyPadForwarding();
                this.releaseKbmPad();
                this.sendBinaryKbmInput(0, 0, 0, 0, []);
            }
            this.lastKbmSig = '';
        } else {
            this.applyPadForwarding();
        }
    }

    /**
     * Helper Method: Sends "nothing pressed" for the keyboard+mouse controller slot, only if it was used
     */
    private releaseKbmPad() {
        if (this.kbmPadSlot >= 0 && this.kbmPadSig) {
            this.sendBinaryControllerInput(this.kbmPadSlot, 0, 0, 0, 0, 0, 0, 0);
        }
        this.kbmPadSlot = -1;
        this.kbmPadSig = '';
    }

    /**
     * Starts or stops sending input
     */
    public toggleInputSharing() {
        if (get(this.sharingInputs)) {
            this.stopInputSharing();
        } else {
            loadControllerProfile();
            this.sharingInputs.set(true);
            const prefs = get(streamInputPrefs);
            this.logEvent?.(`input: sharing on (keyboard=${prefs.keyboard} mouse=${prefs.mouse} captureMouse=${prefs.captureMouse} slots=${JSON.stringify(get(padConfig).slots)} paused=${get(this.inputsPaused)} ws=${this.ws?.readyState === WebSocket.OPEN ? 'open' : 'not open'})`);
            this.heldKeys.clear();
            this.heldMouseButtons = 0;
            this.pendingMouseDx = 0;
            this.pendingMouseDy = 0;
            this.pendingMouseWheel = 0;
            if (!this.inputLoopTimer) {
                this.inputLoopTimer = setInterval(() => this.pollAndSendViewerInputs(), 4);
            }
            this.applyPadForwarding();
        }
    }

    /**
     * Stops sending input
     */
    public stopInputSharing() {
        if (get(this.sharingInputs)) this.logEvent?.('input: sharing off');
        this.sharingInputs.set(false);
        this.heldKeys.clear();
        this.heldMouseButtons = 0;
        this.pendingMouseDx = 0;
        this.pendingMouseDy = 0;
        this.pendingMouseWheel = 0;
        if (this.inputLoopTimer) {
            clearInterval(this.inputLoopTimer);
            this.inputLoopTimer = null;
        }
        if (document.pointerLockElement) {
            try { document.exitPointerLock(); } catch {}
        }
        this.applyPadForwarding();
        this.releaseKbmPad();
        this.sendBinaryKbmInput(0, 0, 0, 0, []);
    }

    /**
     * Helper Method: Reads pads, keys and mouse and sends them
     */
    private pollAndSendViewerInputs() {
        if (get(this.inputsPaused)) return;
        // Real controllers are read and forwarded natively by Rust, see padConfig / src-tauri/src/input/native_gamepad.rs
        // Here: keyboard & mouse, natively, and optionally as a controller of its own, player slot `kbm`.
        // What the host accepts, the viewer's switches and the saved settings decide, see `inputGate.ts`.
        const eff = this.effective();
        const local = get(this.localInputs);
        // Raw keyboard/mouse state feeds the keyboard+mouse CONTROLLER even if native keyboard/mouse
        // forwarding is switched off, that's how the keyboard can be used purely as a controller
        const mouseOk = eff.captureMouse;
        const rawDx = mouseOk ? this.pendingMouseDx : 0, rawDy = mouseOk ? this.pendingMouseDy : 0, rawWheel = mouseOk ? this.pendingMouseWheel : 0;
        const dx = eff.mouse ? rawDx : 0;
        const dy = eff.mouse ? rawDy : 0;
        const wheel = eff.mouse ? rawWheel : 0;
        this.pendingMouseDx = 0;
        this.pendingMouseDy = 0;
        this.pendingMouseWheel = 0;
        const keys = eff.keyboard ? this.heldKeys : new Set<string>();
        const mouseButtons = eff.mouse ? this.heldMouseButtons : 0;
        const now = performance.now();

        const slot = eff.kbmController ? kbmPlayerIndex(get(padConfig)) : -1;
        if (slot !== this.kbmPadSlot) this.releaseKbmPad();
        if (slot >= 0) {
            const profile = get(controllerProfile);
            const ctrlKeys = local.keyboard ? this.heldKeys : new Set<string>();
            const ctrlButtons = local.mouse ? this.heldMouseButtons : 0;
            const evalCtrl = (id: FreamControlId) =>
                evaluateControlBinding(profile.bindings[id], null, ctrlKeys, ctrlButtons, rawDx, rawDy, rawWheel, profile);
            let btns = 0;
            const digitalBits: [FreamControlId, number][] = [
                ['a', 0], ['b', 1], ['x', 2], ['y', 3], ['l1', 4], ['r1', 5],
                ['back', 8], ['start', 9], ['l3', 10], ['r3', 11],
                ['dpadUp', 12], ['dpadDown', 13], ['dpadLeft', 14], ['dpadRight', 15], ['guide', 16]
            ];
            for (const [id, bit] of digitalBits) {
                if (evalCtrl(id) >= 0.5) btns |= 1 << bit;
            }
            const q = (v: number) => Math.round(Math.max(-1.0, Math.min(1.0, v)) * 10000) / 10000;
            const lx = q(evalCtrl('lsRight') - evalCtrl('lsLeft'));
            const ly = q(evalCtrl('lsDown') - evalCtrl('lsUp'));
            const rx = q(evalCtrl('rsRight') - evalCtrl('rsLeft'));
            const ry = q(evalCtrl('rsDown') - evalCtrl('rsUp'));
            const lt = q(Math.max(0.0, evalCtrl('l2')));
            const rt = q(Math.max(0.0, evalCtrl('r2')));
            const sig = `${btns}:${lx}:${ly}:${rx}:${ry}:${lt}:${rt}`;
            // Like the native path: nothing is sent for a slot until it is actually used
            const used = this.kbmPadSig !== '' || sig !== '0:0:0:0:0:0:0';
            if (used && (sig !== this.kbmPadSig || now - this.kbmPadTime >= 50)) {
                this.sendBinaryControllerInput(slot, btns, lx, ly, rx, ry, lt, rt);
                this.kbmPadSlot = slot;
                this.kbmPadSig = sig;
                this.kbmPadTime = now;
            }
        }

        // Native Keyboard & Mouse state, for Keyboard/Mouse mode & Remote Play, keyboard resp, mouse is sent
        // as "nothing pressed" when its forwarding is disabled in the settings
        const abs = eff.mouse ? this.pendingMouseAbs : null;
        this.pendingMouseAbs = null;
        if (abs) this.sendBinaryAbsInput(abs.x, abs.y);

        const keysArr = Array.from(keys);
        const kbmSig = `${keysArr.join(',')}:${mouseButtons}`;
        if (dx !== 0 || dy !== 0 || wheel !== 0 || kbmSig !== this.lastKbmSig || (keysArr.length > 0 && now - this.lastKbmTime >= 50)) {
            this.sendBinaryKbmInput(dx, dy, wheel, mouseButtons, keysArr);
            this.lastKbmSig = kbmSig;
            this.lastKbmTime = now;
        }
    }

    /**
     * Logs once per session that inputs go through IPC because the local WebSocket is not open
     */
    private loggedIpcFallback = false;
    /**
     * Helper Method: Logs once that input goes over IPC
     */
    private noteIpcFallback() {
        if (this.loggedIpcFallback) return;
        this.loggedIpcFallback = true;
        this.logEvent?.(`input: local WebSocket not open (state ${this.ws?.readyState ?? 'none'}), sending inputs via IPC`);
    }

    /**
     * Helper Method: Sends a pad state
     * @param padId: number
     * @param buttons: number
     * @param lx: number
     * @param ly: number
     * @param rx: number
     * @param ry: number
     * @param lt: number
     * @param rt: number
     */
    private sendBinaryControllerInput(padId: number, buttons: number, lx: number, ly: number, rx: number, ry: number, lt: number, rt: number) {
        if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
            this.noteIpcFallback();
            invoke('send_remote_input', {
                targetUserId: this.watchingPeerId,
                input: { padId, keys: [], buttons, lx, ly, rx, ry, lt, rt, mouseDx: 0, mouseDy: 0, mouseWheel: 0, mouseButtons: 0 }
            }).catch(() => {});
            return;
        }

        const tLen = this.encodedPeerId.byteLength;
        const buf = new ArrayBuffer(31 + tLen);
        const view = new DataView(buf);
        // 'I'
        view.setUint8(0, 0x49);
        view.setUint8(1, tLen);
        view.setUint8(2, padId);
        view.setUint32(3, buttons >>> 0, false);
        view.setFloat32(7, lx, false);
        view.setFloat32(11, ly, false);
        view.setFloat32(15, rx, false);
        view.setFloat32(19, ry, false);
        view.setFloat32(23, lt, false);
        view.setFloat32(27, rt, false);
        new Uint8Array(buf, 31, tLen).set(this.encodedPeerId);
        this.ws.send(buf);
    }

    /**
     * Helper Method: Absolute mouse position, 0..1 of the picture each, WebSocket only
     * @param x: number
     * @param y: number
     */
    private sendBinaryAbsInput(x: number, y: number) {
        if (!this.ws || this.ws.readyState !== WebSocket.OPEN) return;
        const tLen = this.encodedPeerId.byteLength;
        const buf = new ArrayBuffer(6 + tLen);
        const view = new DataView(buf);
        // 'A'
        view.setUint8(0, 0x41);
        view.setUint8(1, tLen);
        view.setUint16(2, Math.round(Math.max(0, Math.min(1, x)) * 65535), false);
        view.setUint16(4, Math.round(Math.max(0, Math.min(1, y)) * 65535), false);
        new Uint8Array(buf, 6, tLen).set(this.encodedPeerId);
        this.ws.send(buf);
    }

    /**
     * Helper Method: Sends keys and mouse
     * @param dx: number
     * @param dy: number
     * @param wheel: number
     * @param mouseButtons: number
     * @param keys: string[]
     */
    private sendBinaryKbmInput(dx: number, dy: number, wheel: number, mouseButtons: number, keys: string[]) {
        const clampedDx = Math.max(-32767, Math.min(32767, Math.round(dx)));
        const clampedDy = Math.max(-32767, Math.min(32767, Math.round(dy)));
        const clampedWheel = Math.max(-127, Math.min(127, Math.round(wheel)));

        if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
            this.noteIpcFallback();
            invoke('send_remote_input', {
                targetUserId: this.watchingPeerId,
                input: { padId: 0, keys, buttons: 0, lx: 0, ly: 0, rx: 0, ry: 0, lt: 0, rt: 0, mouseDx: clampedDx, mouseDy: clampedDy, mouseWheel: clampedWheel, mouseButtons }
            }).catch(() => {});
            return;
        }

        const keysCsvBytes = this.textEncoder.encode(keys.join(','));
        const tLen = this.encodedPeerId.byteLength;
        const buf = new ArrayBuffer(10 + tLen + keysCsvBytes.byteLength);
        const view = new DataView(buf);
        view.setUint8(0, 0x4b);
        view.setUint8(1, tLen);
        view.setInt16(2, clampedDx, false);
        view.setInt16(4, clampedDy, false);
        view.setInt16(6, clampedWheel, false);
        view.setUint8(8, mouseButtons & 0x1f);
        view.setUint8(9, Math.min(255, keys.length));
        new Uint8Array(buf, 10, tLen).set(this.encodedPeerId);
        new Uint8Array(buf, 10 + tLen, keysCsvBytes.byteLength).set(keysCsvBytes);
        this.ws.send(buf);
    }
}