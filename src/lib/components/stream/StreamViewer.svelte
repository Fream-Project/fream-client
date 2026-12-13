<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { t } from 'svelte-i18n';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import { invoke } from '@tauri-apps/api/core';
    import { setWatchingStream, sendRemoteBitrateRequest, sendRemoteQualityRequest, sendRemoteCodecRequest, getStreamPadPlayers, type StreamFrameEvent } from '#lib/api/multiplayer.ts';
    import { loadStreamCodec, canDecodeH264, markH264DecodeFailed, PICTURE_PREFS_KEY, FPS_LEVELS, type StreamCodec } from '#lib/stream/codecPrefs.ts';
    import StreamInputSettings from './StreamInputSettings.svelte';
    import StreamCodecSetting from './StreamCodecSetting.svelte';
    import { streamInputPrefs } from '#lib/stream/inputPrefs.ts';
    import { padConfig, kbmPlayerIndex } from '#lib/stream/padConfig.ts';
    import { StreamClientSession } from '#lib/stream/streamClient.ts';
    import { getRemotePlayPeerStatus } from '#lib/tauri/library.ts';
    import ControllerBindModal from './ControllerBindModal.svelte';
    import { viewerHotkey, anyForwarded, effectiveInputs, sanitizePermissions, type InputKind } from '#lib/stream/inputGate.ts';

    export let watchingPeerId: string;
    export let watchingPeerName: string;
    export let wsPort: number = 0;
    export let isFullscreen: boolean;
    export let autoEnableInputs: boolean = false;
    /**
     * Remote Play: the viewer controls the stream quality and can trigger a re-crop on the host
     */
    export let remotePlay: boolean = false;
    export let onClose: () => void;
    export let onToggleFullscreen: () => void;

    let session: StreamClientSession;
    let streamStageElement: HTMLDivElement | null = null;
    let remoteCanvasElement: HTMLCanvasElement | null = null;
    let remoteImgElement: HTMLImageElement | null = null;
    let renderCodec: StreamClientSession['renderCodec'];
    let h264Failed: StreamClientSession['h264Failed'];

    let viewerStreamVolume = 100;
    let showControllerBindModal = false;
    let unlistenStreamStopped: UnlistenFn | null = null;
    let unlistenRemoteFrameFallback: UnlistenFn | null = null;
    let unlistenAutoQuality: UnlistenFn | null = null;
    let unlistenPadPlayers: UnlistenFn | null = null;
    /**
     * Call: players the streamer gave our controllers, local slot -> 0-based player
     */
    let hostPadPlayers: Record<number, number> = {};

    let activeBlobUrl: StreamClientSession['activeBlobUrl'];
    let telemetry: StreamClientSession['telemetry'];
    let hasRemoteFrame: StreamClientSession['hasRemoteFrame'];
    let sharingInputs: StreamClientSession['sharingInputs'];
    let wsConnected: StreamClientSession['wsConnected'];
    let receivedPacketCount: StreamClientSession['receivedPacketCount'];
    let wrongSenderPacketCount: StreamClientSession['wrongSenderPacketCount'];
    let permissions: StreamClientSession['permissions'];
    let localInputs: StreamClientSession['localInputs'];
    let h264Unusable: StreamClientSession['h264Unusable'];
    let unlistenPermissions: UnlistenFn | null = null;

    // Quality is chosen HERE, on the RECEIVING device, Remote Play, the bitrate only matters for H.264;
    // MJPEG is controlled by its compression level, it has no rate control
    const STREAM_BITRATE_KEY = 'fream_stream_bitrate_kbps_v2';
    const H264_BITRATES = [5000, 10000, 20000, 30000, 50000];
    let streamBitrateKbps = 20000;
    // H.264 constant quality, "QP", like a manual encode: lower = better, more data. 0 = bitrate mode
    const H264_QP_LEVELS = [16, 20, 23, 26, 30];
    const H264_QP_KEY = 'fream_stream_h264_qp_v1';
    let h264Qp = 0;
    /**
     * QP mode the host's pipeline currently runs with, it starts every session in bitrate mode
     */
    let hostQp = 0;

    // Automatic quality, default: the viewer measures loss / transfer time / delay and adapts the H.264
    // bitrate resp. the JPEG quality, Rust: `run_auto_quality`. Only active when "automatic" is selected
    const AUTO_QUALITY_KEY = 'fream_stream_auto_quality_v1';
    let autoQuality = true;
    let autoKbps = 10000;
    let autoJpegQ = 85;

    /**
     * Bitrate in use, auto or chosen
     * @return number kbps
     */
    function effectiveKbps(): number {
        return autoQuality ? autoKbps : streamBitrateKbps;
    }

    /**
     * Session log, Remote Play and screen sharing, see `streaming/log.rs`.
     * @param line: string
     */
    function rpLog(line: string) {
        invoke('stream_log_event', { line }).catch(() => {});
    }

    /**
     * Sends the auto bitrate
     */
    function applyAutoQuality() {
        if (!remotePlay) return;
        if (autoQuality) {
            const start = p2pStatus === 'relay' ? Math.min(streamBitrateKbps, 6000) : streamBitrateKbps;
            autoKbps = start;
            autoJpegQ = jpegQuality;
            invoke('set_stream_auto_quality', { targetUserId: watchingPeerId, startKbps: start, startJpegQuality: jpegQuality }).catch(() => {});
        } else {
            invoke('set_stream_auto_quality', { targetUserId: null, startKbps: 0, startJpegQuality: 0 }).catch(() => {});
        }
    }

    /**
     * Turns auto quality on or off
     * @param on: boolean on
     */
    function setAutoQuality(on: boolean) {
        autoQuality = on;
        try { localStorage.setItem(AUTO_QUALITY_KEY, on ? '1' : '0'); } catch {}
        rpLog(`quality: automatic ${on ? 'on' : 'off'}`);
        applyAutoQuality();
    }

    /**
     * Loads the saved bitrate
     */
    function loadStreamBitratePref() {
        try {
            const saved = Number(localStorage.getItem(STREAM_BITRATE_KEY));
            if (H264_BITRATES.includes(saved)) streamBitrateKbps = saved;
            const qp = Number(localStorage.getItem(H264_QP_KEY));
            h264Qp = H264_QP_LEVELS.includes(qp) ? qp : 0;
            autoQuality = localStorage.getItem(AUTO_QUALITY_KEY) !== '0';
            if (autoQuality) h264Qp = 0;
        } catch {}
    }

    /**
     * H.264 setting from the menu: `auto`, `br:<kbps>`, bitrate mode or `qp:<n>`, constant quality
     * @param value: string
     */
    function changeH264Quality(value: string) {
        const [mode, raw] = value.split(':');
        const n = Number(raw);
        if (mode === 'auto') {
            h264Qp = 0;
            try { localStorage.setItem(H264_QP_KEY, '0'); } catch {}
            setAutoQuality(true);
            void requestPipeline('h264');
            return;
        }
        if (autoQuality) setAutoQuality(false);
        rpLog(`quality: H.264 ${value}`);
        if (mode === 'qp' && H264_QP_LEVELS.includes(n)) {
            h264Qp = n;
        } else if (mode === 'br' && H264_BITRATES.includes(n)) {
            h264Qp = 0;
            changeStreamBitrate(n);
        } else {
            return;
        }
        try { localStorage.setItem(H264_QP_KEY, String(h264Qp)); } catch {}
        void requestPipeline('h264');
    }

    /**
     * Asks the host for a bitrate
     * @param kbps: number bitrate
     */
    function changeStreamBitrate(kbps: number) {
        streamBitrateKbps = kbps;
        try { localStorage.setItem(STREAM_BITRATE_KEY, String(kbps)); } catch {}
        sendRemoteBitrateRequest(watchingPeerId, kbps).catch(() => {});
    }

    // Picture quality of Remote Play, sent to the host
    // MJPEG has a fixed JPEG level and optional full color 4:4:4, both codecs have a frame limit and a resolution cap
    const JPEG_QUALITY_LEVELS = [92, 85, 75, 60];
    let jpegQuality = 85;
    let chroma444 = false;
    // Max frames per second the host sends, 0 = unlimited, for strong LAN setups, a new session also renders the
    // game at this rate, gamescope, so raising it above the session's start value takes effect next session
    let maxFps = 60;
    // Cap for the transmitted resolution, 'full' = the game's render size = this device's screen
    const RESOLUTION_CAPS = ['full', '1920x1080', '1600x1000', '1280x800'];
    let maxRes = 'full';

    /**
     * Loads saved picture settings
     */
    function loadPicturePrefs() {
        try {
            const p = JSON.parse(localStorage.getItem(PICTURE_PREFS_KEY) || '{}');
            jpegQuality = JPEG_QUALITY_LEVELS.includes(p?.jpegQuality) ? p.jpegQuality : 85;
            chroma444 = p?.chroma444 === true;
            maxFps = FPS_LEVELS.includes(p?.maxFps) ? p.maxFps : 60;
            maxRes = RESOLUTION_CAPS.includes(p?.maxRes) ? p.maxRes : 'full';
        } catch {}
    }

    /**
     * Sends picture settings to the host
     */
    function sendPicturePrefs() {
        if (!remotePlay) return;
        const [w, h] = maxRes === 'full' ? [0, 0] : maxRes.split('x').map(Number);
        sendRemoteQualityRequest(watchingPeerId, autoQuality ? autoJpegQ : jpegQuality, chroma444, maxFps, w, h).catch(() => {});
    }

    /**
     * MJPEG compression from the menu: `auto` or a fixed JPEG quality
     * @param value: string
     */
    function changeJpegCompression(value: string) {
        if (value === 'auto') {
            setAutoQuality(true);
            sendPicturePrefs();
            return;
        }
        if (autoQuality) setAutoQuality(false);
        changePicturePrefs({ q: Number(value) });
    }

    /**
     * Changes and sends picture settings
     * @param change: object changed values
     */
    function changePicturePrefs(change: { q?: number; c444?: boolean; fps?: number; res?: string }) {
        if (change.q !== undefined) jpegQuality = change.q;
        if (change.c444 !== undefined) chroma444 = change.c444;
        if (change.fps !== undefined) maxFps = change.fps;
        if (change.res !== undefined) maxRes = change.res;
        try { localStorage.setItem(PICTURE_PREFS_KEY, JSON.stringify({ jpegQuality, chroma444, maxFps, maxRes })); } catch {}
        rpLog(`picture: jpeg=${jpegQuality} chroma=${chroma444 ? '444' : '420'} fps=${maxFps || 'unlimited'} res=${maxRes}`);
        sendPicturePrefs();
    }

    // Stats: session timer, optionally pinned as a small overlay, stalls are written to the Remote Play log
    const STATS_PINNED_KEY = 'fream_stream_stats_pinned_v1';
    let statsPinned = false;
    let sessionStartedAt: number | null = null;
    let clockNow = Date.now();
    let clockTimer: ReturnType<typeof setInterval> | null = null;

    /**
     * Keeps the stats visible
     * @param pinned: boolean pinned
     */
    function setStatsPinned(pinned: boolean) {
        statsPinned = pinned;
        try { localStorage.setItem(STATS_PINNED_KEY, pinned ? '1' : '0'); } catch {}
    }

    /**
     * Duration as text
     * @param ms: number milliseconds
     * @return string Text
     */
    function formatDuration(ms: number): string {
        const total = Math.max(0, Math.floor(ms / 1000));
        const h = Math.floor(total / 3600);
        const m = Math.floor((total % 3600) / 60);
        const sec = total % 60;
        const mm = String(m).padStart(2, '0');
        const ss = String(sec).padStart(2, '0');
        return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
    }

    $: if (telemetry && $hasRemoteFrame && sessionStartedAt === null) {
        sessionStartedAt = Date.now();
        sendPicturePrefs();
        applyAutoQuality();
    }

    // Codec, Remote Play: switched LIVE on the host, it restarts its capture pipeline, ~1-2 s, the new
    // pipeline starts with default settings, so the picture settings are re-sent once the new codec arrives
    let codecSwitching = false;
    let codecSwitchTimer: ReturnType<typeof setTimeout> | null = null;
    let lastSeenCodec: string | null = null;
    let initialCodecChecked = false;

    /**
     * Asks the host for `codec`, + the H.264 QP mode. The host decides: a new QP within QP mode is applied
     * live, a codec or mode change restarts its capture pipeline, ~1-2 s
     * @param codec: StreamCodec
     */
    async function requestPipeline(codec: StreamCodec) {
        if (!remotePlay || !$hasRemoteFrame) return;
        if (codec === 'h264' && !canDecodeH264()) return;
        const qp = codec === 'h264' ? h264Qp : 0;
        const codecChange = $renderCodec !== codec;
        const modeChange = codec === 'h264' && (qp > 0) !== (hostQp > 0);
        if (!codecChange && !modeChange && qp === hostQp) return;
        hostQp = qp;
        if (codecChange || modeChange) {
            codecSwitching = true;
            if (codecSwitchTimer) clearTimeout(codecSwitchTimer);
            if (codecChange) {
                // Cleared when the new codec arrives, fallback if the host can't switch, no H.264 encoder
                codecSwitchTimer = setTimeout(() => { codecSwitching = false; }, 12000);
            } else {
                // Same codec, restarted pipeline: no visible signal -> re-send the settings after the restart
                codecSwitchTimer = setTimeout(() => {
                    codecSwitching = false;
                    sendRemoteBitrateRequest(watchingPeerId, effectiveKbps()).catch(() => {});
                    sendPicturePrefs();
                }, 3000);
            }
        }
        rpLog(`codec: request ${codec}${codec === 'h264' ? ` (${qp > 0 ? `QP ${qp}` : `${effectiveKbps()} kbps`})` : ''}`);
        sendRemoteCodecRequest(watchingPeerId, codec, qp).catch(() => { codecSwitching = false; });
    }

    // H.264 cannot be decoded here after all: remember it, new sessions use MJPEG and switch this one now
    let h264FallbackDone = false;
    $: if (remotePlay && h264Failed && $h264Failed && !h264FallbackDone) {
        h264FallbackDone = true;
        markH264DecodeFailed();
        rpLog('codec: H.264 cannot be decoded on this device, switching to MJPEG');
        sendRemoteCodecRequest(watchingPeerId, 'jpeg', 0).catch(() => {});
    }

    // Screen sharing in a call: this device cannot show H.264, decoder fails or stays black even with the software
    // decoder, so the streamer is asked for MJPEG, which every viewer can show
    let callFallbackRequested = false;
    $: if (!remotePlay && h264Unusable && $h264Unusable && !callFallbackRequested) {
        callFallbackRequested = true;
        rpLog('codec: asking the streamer for MJPEG');
        sendRemoteCodecRequest(watchingPeerId, 'jpeg', 0).catch(() => {});
    }
    $: if (h264Unusable && !$h264Unusable) callFallbackRequested = false;

    /**
     * Asks the host for a codec
     * @param codec: StreamCodec codec
     */
    function requestCodec(codec: StreamCodec) {
        void requestPipeline(codec);
    }

    $: if (renderCodec && $renderCodec && $renderCodec !== lastSeenCodec) {
        const switched = lastSeenCodec !== null;
        lastSeenCodec = $renderCodec;
        rpLog(`codec: now receiving ${$renderCodec}`);
        if (switched) {
            codecSwitching = false;
            if (codecSwitchTimer) clearTimeout(codecSwitchTimer);
            if (remotePlay) sendRemoteBitrateRequest(watchingPeerId, effectiveKbps()).catch(() => {});
            sendPicturePrefs();
        }
        // The session started with another codec than the one set on this device -> switch once
        if (!initialCodecChecked) {
            initialCodecChecked = true;
            const wanted = loadStreamCodec();
            // Also when the codec is right but QP mode is wanted, sessions always start in bitrate mode
            if (wanted !== $renderCodec || (wanted === 'h264' && h264Qp > 0)) void requestPipeline(wanted);
        }
    }

    // Diagnostics, shown while waiting for the first frame
    let p2pStatus: 'connecting' | 'direct' | 'relay' | 'unknown' = 'connecting';
    let signalingConnected = false;
    /**
     * Debugging: address of the direct link and our own P2P addresses, not available over the relay
     */
    let peerEndpoint: string | null = null;
    let ownCandidates: string[] = [];
    let diagPollTimer: ReturnType<typeof setInterval> | null = null;

    // Wi-Fi of THIS device, Remote Play only: band / signal warning and the low-latency mode's state
    type WifiStatus = { wifi: boolean; band: string | null; freqMhz: number | null; signalDbm: number | null; weak: boolean; optimization: string };
    let wifiStatus: WifiStatus | null = null;
    let wifiAllowState: 'idle' | 'busy' | 'done' | 'failed' = 'idle';
    $: wifiSlow = Boolean(wifiStatus?.wifi && wifiStatus.band === '2.4');
    $: wifiWeak = Boolean(wifiStatus?.wifi && !wifiSlow && wifiStatus.weak);

    /**
     * Reads the Wi-Fi state
     */
    async function pollWifiStatus() {
        if (!remotePlay) return;
        try {
            wifiStatus = await invoke<WifiStatus>('get_remote_play_wifi_status');
        } catch {
            wifiStatus = null;
        }
    }

    /**
     * Allows the Wi-Fi tuning
     */
    async function allowWifiTuning() {
        wifiAllowState = 'busy';
        try {
            await invoke('allow_wifi_tuning');
            wifiAllowState = 'done';
            rpLog('wifi: low-latency mode allowed (polkit rule installed)');
        } catch (e) {
            wifiAllowState = 'failed';
            rpLog(`wifi: allowing the low-latency mode failed: ${e}`);
        }
    }

    /**
     * Reads the connection state
     */
    async function pollP2pDiagStatus() {
        void pollWifiStatus();
        try {
            const status = await getRemotePlayPeerStatus(watchingPeerId);
            signalingConnected = status.signalingConnected;
            peerEndpoint = status.peerEndpoint ?? null;
            ownCandidates = status.ownCandidates ?? [];
            const prev = p2pStatus;
            if (!status.peerKnown) p2pStatus = 'unknown';
            else if (status.connected) p2pStatus = 'direct';
            else if (status.relayed) p2pStatus = 'relay';
            else p2pStatus = 'connecting';
            if (prev !== p2pStatus && (p2pStatus === 'direct' || p2pStatus === 'relay')) rpLog(`connection: ${p2pStatus}`);
        } catch {
            signalingConnected = false;
            p2pStatus = 'unknown';
        }
    }

    // Menu: opened via Ctrl+Shift+M or the small transparent corner button, while it is open, mouse &
    // keyboard stay LOCAL, nothing is forwarded, pointer lock released, so the menu is actually usable
    let menuOpen = false;
    let showHint = true;
    let hintTimer: ReturnType<typeof setTimeout> | null = null;

    /**
     * Opens or closes the menu
     * @param open: boolean open
     */
    function setMenuOpen(open: boolean) {
        menuOpen = open;
        if (session) session.setInputsPaused(open);
        if (open) showHint = false;
    }

    /**
     * Keyboard input is sent
     * @return boolean true if sent
     */
    function forwarding(): boolean {
        return Boolean(session) && $sharingInputs && !menuOpen && !showControllerBindModal;
    }

    /**
     * Keyboard resp, mouse are captured only if they actually go to the host: the host accepts them, the viewer
     * did not switch them off and they are forwarded, or act as a controller. See `inputGate.ts`.
     * @return boolean
     */
    function forwardingKeyboard(): boolean {
        return forwarding() && session.effective().captureKeyboard;
    }
    /**
     * Mouse input is sent
     * @return boolean true if sent
     */
    function forwardingMouse(): boolean {
        return forwarding() && session.effective().captureMouse;
    }

    // What goes to the host right now, recomputed when any of its inputs changes
    $: eff = session && permissions && localInputs
        ? effectiveInputs({
            active: $sharingInputs && !menuOpen && !showControllerBindModal,
            permissions: $permissions,
            local: $localInputs,
            prefs: $streamInputPrefs,
            kbmControllerSlot: kbmPlayerIndex($padConfig),
        })
        : null;
    // The mouse must never stay locked once it is not forwarded any more, host revoked it, Ctrl+Alt+M
    $: if (eff && !eff.captureMouse && typeof document !== 'undefined' && document.pointerLockElement) {
        try { document.exitPointerLock(); } catch {}
    }

    // Short notice after a hotkey, which device, on / off, and whether the host accepts it at all
    const INPUT_KINDS: InputKind[] = ['controller', 'keyboard', 'mouse'];
    let inputNotice: { kind: InputKind; on: boolean; hostAllows: boolean } | null = null;
    let inputNoticeTimer: ReturnType<typeof setTimeout> | null = null;

    /**
     * Turns an input on or off
     * @param kind: InputKind input
     */
    function toggleLocalInput(kind: InputKind) {
        const on = session.toggleLocal(kind);
        inputNotice = { kind, on, hostAllows: $permissions[kind] };
        if (inputNoticeTimer) clearTimeout(inputNoticeTimer);
        inputNoticeTimer = setTimeout(() => { inputNotice = null; }, 2500);
    }

    /**
     * Sends a pressed key
     * @param e: KeyboardEvent event
     */
    function onKeyDown(e: KeyboardEvent) {
        const hotkey = viewerHotkey(e);
        if (hotkey === 'menu') {
            e.preventDefault();
            setMenuOpen(!menuOpen);
            return;
        }
        if (hotkey) {
            e.preventDefault();
            if (!e.repeat) toggleLocalInput(hotkey);
            return;
        }
        if (e.code === 'F11') {
            e.preventDefault();
            onToggleFullscreen();
            return;
        }
        if (menuOpen && e.code === 'Escape' && !showControllerBindModal) {
            e.preventDefault();
            setMenuOpen(false);
            return;
        }
        if (forwardingKeyboard()) { e.preventDefault(); session.heldKeys.add(e.code); }
        else noteKeyNotForwarded();
    }

    /**
     * Session log: why a key press stayed local, once per reason
     */
    const loggedKeyReasons = new Set<string>();
    /**
     * Logs once that keys are not sent
     */
    function noteKeyNotForwarded() {
        if (!remotePlay) return;
        const reason = !session ? 'no session'
            : !$sharingInputs ? 'input sharing is off'
            : menuOpen ? 'menu open'
            : showControllerBindModal ? 'controller binding dialog open'
            : !$permissions.keyboard ? 'the host does not accept keyboard input'
            : !$localInputs.keyboard ? 'keyboard switched off on this device (Ctrl+Alt+K)'
            : 'keyboard forwarding disabled in the input settings';
        if (loggedKeyReasons.has(reason)) return;
        loggedKeyReasons.add(reason);
        rpLog(`input: key press not forwarded: ${reason}`);
    }

    /**
     * Logs the window focus
     */
    function onWindowFocus() { rpLog('input: viewer window focused'); }
    /**
     * Logs the focus loss
     */
    function onWindowBlur() { rpLog('input: viewer window lost focus (keyboard goes to another window)'); }

    let lastLoggedPrefs = '';
    $: {
        const p = JSON.stringify({ ...$streamInputPrefs, slots: $padConfig.slots, disabled: $padConfig.disabled });
        if (p !== lastLoggedPrefs) {
            if (lastLoggedPrefs) rpLog(`input: settings changed ${p}`);
            lastLoggedPrefs = p;
        }
    }
    /**
     * Sends a released key
     * @param e: KeyboardEvent event
     */
    function onKeyUp(e: KeyboardEvent) {
        if (viewerHotkey(e)) return;
        if (forwardingKeyboard()) { e.preventDefault(); session.heldKeys.delete(e.code); }
    }
    /**
     * Remote Play: the host's picture contains no mouse cursor, so this device's own cursor is shown over it and
     * its position is sent, absolute, it is hidden after `CURSOR_IDLE_MS` without movement
     * "Capture the mouse" for mouse camera games or the mouse as controller need relative motion
     * then a click captures the mouse with pointer lock
     */
    const CURSOR_IDLE_MS = 20000;
    let cursorIdle = false;
    let cursorIdleTimer: ReturnType<typeof setTimeout> | null = null;
    $: absoluteMouse = remotePlay && !$streamInputPrefs.captureMouse && kbmPlayerIndex($padConfig) < 0;
    $: if (absoluteMouse && typeof document !== 'undefined' && document.pointerLockElement) {
        try { document.exitPointerLock(); } catch {}
    }

    /**
     * Shows the cursor for a moment
     */
    function markCursorActive() {
        cursorIdle = false;
        if (cursorIdleTimer) clearTimeout(cursorIdleTimer);
        cursorIdleTimer = setTimeout(() => { cursorIdle = true; }, CURSOR_IDLE_MS);
    }

    /**
     * The picture's rectangle on screen, the stage letterboxes it with `object-fit: contain`.
     * @return object
     */
    function pictureRect(): { left: number; top: number; width: number; height: number } | null {
        if (!streamStageElement) return null;
        const h264 = $renderCodec === 'h264';
        const w = h264 ? remoteCanvasElement?.width ?? 0 : remoteImgElement?.naturalWidth ?? 0;
        const h = h264 ? remoteCanvasElement?.height ?? 0 : remoteImgElement?.naturalHeight ?? 0;
        const stage = streamStageElement.getBoundingClientRect();
        if (w <= 0 || h <= 0 || stage.width <= 0 || stage.height <= 0) return null;
        const scale = Math.min(stage.width / w, stage.height / h);
        const dw = w * scale, dh = h * scale;
        return { left: stage.left + (stage.width - dw) / 2, top: stage.top + (stage.height - dh) / 2, width: dw, height: dh };
    }

    /**
     * Sends mouse movement
     * @param e: MouseEvent event
     */
    function onMouseMove(e: MouseEvent) {
        markCursorActive();
        if (!forwardingMouse()) return;
        if (absoluteMouse) {
            const r = pictureRect();
            if (r) session.pendingMouseAbs = { x: (e.clientX - r.left) / r.width, y: (e.clientY - r.top) / r.height };
            return;
        }
        session.pendingMouseDx += e.movementX;
        session.pendingMouseDy += e.movementY;
    }
    /**
     * Sends a pressed button
     * @param e: MouseEvent event
     */
    function onMouseDown(e: MouseEvent) {
        if (!forwardingMouse()) return;
        session.heldMouseButtons = e.buttons & 0x1f;
        if (absoluteMouse) return;
        if (streamStageElement && document.pointerLockElement !== streamStageElement) {
            try { (streamStageElement.requestPointerLock() as unknown as Promise<void> | undefined)?.catch?.(() => {}); } catch {}
        }
    }
    /**
     * Sends a released button
     * @param e: MouseEvent event
     */
    function onMouseUp(e: MouseEvent) { if (forwardingMouse()) session.heldMouseButtons = e.buttons & 0x1f; }
    /**
     * Sends wheel steps
     * @param e: WheelEvent event
     */
    function onWheel(e: WheelEvent) {
        if (forwardingMouse()) { e.preventDefault(); session.pendingMouseWheel += e.deltaY < 0 ? 1 : -1; }
    }

    /**
     * Applies the stream volume
     */
    function handleViewerVolumeChange() {
        setWatchingStream(watchingPeerId, viewerStreamVolume / 100.0).catch(() => {});
    }

    $: if (session && wsPort > 0) {
        session.updateWsPort(wsPort);
    }

    onMount(async () => {
        session = new StreamClientSession(watchingPeerId, wsPort, rpLog, remotePlay);
        activeBlobUrl = session.activeBlobUrl;
        telemetry = session.telemetry;
        hasRemoteFrame = session.hasRemoteFrame;
        sharingInputs = session.sharingInputs;
        wsConnected = session.wsConnected;
        receivedPacketCount = session.receivedPacketCount;
        wrongSenderPacketCount = session.wrongSenderPacketCount;
        renderCodec = session.renderCodec;
        h264Failed = session.h264Failed;
        permissions = session.permissions;
        localInputs = session.localInputs;
        h264Unusable = session.h264Unusable;
        session.attachCanvas(remoteCanvasElement);
        session.onDecoderLag = () => {
            if (remotePlay && autoQuality) invoke('report_stream_decoder_lag', { peerId: watchingPeerId }).catch(() => {});
        };
        loadStreamBitratePref();
        autoKbps = streamBitrateKbps;
        // Only in Remote Play does the viewer set the picture, in a call the streamer does
        if (remotePlay) sendRemoteBitrateRequest(watchingPeerId, effectiveKbps()).catch(() => {});
        loadPicturePrefs();
        sendPicturePrefs();
        try { statsPinned = localStorage.getItem(STATS_PINNED_KEY) === '1'; } catch {}
        clockTimer = setInterval(() => { clockNow = Date.now(); }, 1000);

        if (wsPort > 0) {
            session.start();
        } else {
            try {
                const cfg: any = await setWatchingStream(watchingPeerId, 1.0);
                if (cfg?.wsPort) {
                    wsPort = Number(cfg.wsPort);
                    session.updateWsPort(wsPort);
                }
            } catch {}
        }
        if (autoEnableInputs) session.toggleInputSharing();

        void pollP2pDiagStatus();
        // The connection mode, direct / relay is always shown, so keep polling while streaming, cheap, local
        diagPollTimer = setInterval(() => { void pollP2pDiagStatus(); }, 1500);

        hintTimer = setTimeout(() => { showHint = false; }, 6000);
        markCursorActive();

        unlistenRemoteFrameFallback = await listen('fream://stream-remote-frame', (event: any) => {
            const ev: StreamFrameEvent = event.payload;
            if (ev?.senderId === watchingPeerId && ev?.dataUrl && !$hasRemoteFrame) {
                hasRemoteFrame.set(true);
                activeBlobUrl.set(ev.dataUrl);
            }
        });

        unlistenAutoQuality = await listen('fream://stream-auto-quality', (ev: any) => {
            const p = ev.payload;
            if (!autoQuality || p?.peerId !== watchingPeerId) return;
            if (p.codec === 'h264') {
                autoKbps = Number(p.kbps) || autoKbps;
                sendRemoteBitrateRequest(watchingPeerId, autoKbps).catch(() => {});
            } else {
                autoJpegQ = Number(p.jpegQuality) || autoJpegQ;
                sendPicturePrefs();
            }
        });

        if (!remotePlay) {
            // Which inputs the streamer accepts from us: only those are captured, never a mouse it ignores
            unlistenPermissions = await listen('fream://stream-input-permissions', (ev: any) => {
                if (ev.payload?.peerId === watchingPeerId) session.setPermissions(sanitizePermissions(ev.payload.permissions));
            });
            session.setPermissions(sanitizePermissions(await invoke('get_stream_input_permissions', { peerId: watchingPeerId }).catch(() => null)));
            hostPadPlayers = await getStreamPadPlayers(watchingPeerId).catch(() => ({}));
            unlistenPadPlayers = await listen('fream://stream-pad-players', (ev: any) => {
                if (ev.payload?.peerId === watchingPeerId) hostPadPlayers = ev.payload.players ?? {};
            });
        }
        unlistenStreamStopped = await listen('fream://stream-stopped', (ev: any) => {
            if (ev.payload === watchingPeerId) onClose();
        });
    });

    onDestroy(() => {
        if (unlistenStreamStopped) unlistenStreamStopped();
        if (unlistenRemoteFrameFallback) unlistenRemoteFrameFallback();
        if (unlistenAutoQuality) unlistenAutoQuality();
        if (unlistenPadPlayers) unlistenPadPlayers();
        if (unlistenPermissions) unlistenPermissions();
        if (inputNoticeTimer) clearTimeout(inputNoticeTimer);
        if (remotePlay) invoke('set_stream_auto_quality', { targetUserId: null, startKbps: 0, startJpegQuality: 0 }).catch(() => {});
        if (diagPollTimer) clearInterval(diagPollTimer);
        if (hintTimer) clearTimeout(hintTimer);
        if (clockTimer) clearInterval(clockTimer);
        if (codecSwitchTimer) clearTimeout(codecSwitchTimer);
        if (cursorIdleTimer) clearTimeout(cursorIdleTimer);
        if (session) session.stop();
    });
</script>

<svelte:window on:keydown={onKeyDown} on:keyup={onKeyUp} on:focus={onWindowFocus} on:blur={onWindowBlur} />

<div class="sv-root">
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
            bind:this={streamStageElement}
            class="mp-stream-window-stage sv-stage"
            class:sv-cursor-hidden={absoluteMouse && cursorIdle && !menuOpen}
            on:mousemove={onMouseMove}
            on:mousedown={onMouseDown}
            on:mouseup={onMouseUp}
            on:wheel={onWheel}
            on:contextmenu|preventDefault
    >
        <img
                bind:this={remoteImgElement}
                src={$activeBlobUrl}
                on:load={(e) => session.onFrameRendered(e.currentTarget as HTMLImageElement)}
                on:error={() => session.onFrameRendered()}
                style="display: {$hasRemoteFrame && $renderCodec !== 'h264' ? 'block' : 'none'};"
                alt={$t('multiplayer.remote_stream_alt')}
                draggable="false"
        />
        <canvas
                bind:this={remoteCanvasElement}
                class="sv-canvas"
                style="display: {$hasRemoteFrame && $renderCodec === 'h264' ? 'block' : 'none'};"
        ></canvas>
        {#if $h264Failed && $renderCodec === 'h264'}
            <div class="sv-codec-error">{$t('stream_codec.decode_failed')}</div>
        {/if}
        {#if !$hasRemoteFrame}
            <div class="sv-waiting">
                <div class="sv-spinner" aria-hidden="true"></div>
                <div class="sv-waiting-title">{$t('multiplayer.waiting_for_video')}</div>
                <div class="sv-waiting-sub">{watchingPeerName}</div>
                <dl class="sv-diag">
                    <dt>{$t('game_page.remote_play.diag.local_ws')}</dt>
                    <dd class={$wsConnected ? 'ok' : 'bad'}>{$wsConnected ? $t('game_page.remote_play.diag.yes') : $t('game_page.remote_play.diag.no')}</dd>
                    <dt>{$t('game_page.remote_play.diag.signaling_ws')}</dt>
                    <dd class={signalingConnected ? 'ok' : 'bad'}>{signalingConnected ? $t('game_page.remote_play.diag.yes') : $t('game_page.remote_play.diag.no')}</dd>
                    <dt>{$t('game_page.remote_play.diag.p2p_status')}</dt>
                    <dd class={p2pStatus === 'direct' ? 'ok' : p2pStatus === 'relay' ? 'warn' : 'bad'}>{$t(`game_page.remote_play.diag.p2p_${p2pStatus}`)}</dd>
                    <dt>{$t('game_page.remote_play.diag.packets')}</dt>
                    <dd>{$receivedPacketCount}{#if $wrongSenderPacketCount > 0} <span class="warn">({$t('game_page.remote_play.diag.wrong_sender', { values: { count: $wrongSenderPacketCount } })})</span>{/if}</dd>
                    <dt>{$t('game_page.remote_play.diag.ws_port')}</dt>
                    <dd>{wsPort || '-'}</dd>
                </dl>
            </div>
        {/if}
    </div>

    {#if statsPinned && $hasRemoteFrame && !menuOpen}
        <div class="sv-stats-overlay" aria-hidden="true">
            <span class={$telemetry.totalMs < 25 ? 'ok' : $telemetry.totalMs <= 50 ? 'warn' : 'bad'}><b class="sv-num" style="--digits: 4">{$telemetry.totalMs.toFixed(0)}</b> ms</span>
            <span><b class="sv-num" style="--digits: 4">{$telemetry.fps}</b> FPS</span>
            <span>{$t('game_page.remote_play.diag.network')} <b class="sv-num" style="--digits: 5">{$telemetry.netMs.toFixed(1)}</b></span>
            <span>{$t('game_page.remote_play.diag.transfer')} <b class="sv-num" style="--digits: 5">{$telemetry.burstMs.toFixed(1)}</b></span>
            <span>{$t('game_page.remote_play.diag.decode')} <b class="sv-num" style="--digits: 5">{$telemetry.decodeMs.toFixed(1)}</b></span>
            {#if $renderCodec}<span><b class="sv-num" style="--digits: 5">{$renderCodec === 'h264' ? 'H.264' : 'MJPEG'}</b></span>{/if}
            <span><b class="sv-num" style="--digits: 4">{$telemetry.frameKb}</b> KB</span>
            {#if $telemetry.frameW > 0}<span><b class="sv-num" style="--digits: 9">{$telemetry.frameW}×{$telemetry.frameH}</b></span>{/if}
            <span class={p2pStatus === 'direct' ? '' : 'warn'}>{$t(`game_page.remote_play.diag.p2p_${p2pStatus}`)}</span>
            <span>{$t('stream_viewer.session_time')} <b class="sv-num" style="--digits: 7">{sessionStartedAt !== null ? formatDuration(clockNow - sessionStartedAt) : '--:--'}</b></span>
            {#if autoQuality && remotePlay}<span>{$t('stream_viewer.auto_short')} {$renderCodec === 'h264' ? `${(autoKbps / 1000).toFixed(1)} Mbit/s` : `q${autoJpegQ}`}</span>{/if}
        </div>
    {/if}

    <!-- Screen sharing: while our inputs reach the streamer, the delay is always visible -->
    {#if !remotePlay && !statsPinned && !menuOpen && $hasRemoteFrame && eff && anyForwarded(eff)}
        {@const latColor = $telemetry.totalMs < 25 ? 'ok' : $telemetry.totalMs <= 50 ? 'warn' : 'bad'}
        <div class="sv-latency-chip" title={$t('stream_viewer.latency_chip_title')} aria-hidden="true">
            <b class="sv-num {latColor}" style="--digits: 3">{$telemetry.totalMs.toFixed(0)}</b> ms
        </div>
    {/if}

    {#if inputNotice && !menuOpen}
        <div class="sv-input-notice" role="status">
            {$t(`stream_viewer.input_${inputNotice.kind}`)}: {inputNotice.on ? $t('stream_viewer.input_on') : $t('stream_viewer.input_off')}
            {#if inputNotice.on && !inputNotice.hostAllows}
                <span class="warn"> ({$t('stream_viewer.input_not_allowed')})</span>
            {/if}
        </div>
    {/if}

    <!-- Always-available, unobtrusive menu button -->
    {#if !menuOpen}
        <button
                type="button"
                class="sv-menu-fab"
                title={$t('stream_viewer.menu_button_title')}
                aria-label={$t('stream_viewer.menu_button_title')}
                on:click={() => setMenuOpen(true)}
        >
            <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"><path fill="currentColor" d="M4 6h16v2H4zm0 5h16v2H4zm0 5h16v2H4z"/></svg>
        </button>
    {/if}

    {#if !menuOpen && $hasRemoteFrame && (p2pStatus === 'relay' || wifiSlow || wifiWeak)}
        <div class="sv-chips">
            {#if p2pStatus === 'relay'}
                <div class="sv-chip" title={$t('stream_viewer.relay_hint')}>{$t('stream_viewer.relay_chip')}</div>
            {/if}
            {#if wifiSlow}
                <div class="sv-chip" title={$t('stream_viewer.wifi_24_hint')}>{$t('stream_viewer.wifi_24_chip')}</div>
            {:else if wifiWeak}
                <div class="sv-chip" title={$t('stream_viewer.wifi_weak_hint')}>{$t('stream_viewer.wifi_weak_chip')}</div>
            {/if}
        </div>
    {/if}

    {#if showHint && !menuOpen}
        <div class="sv-hint">{$t('stream_viewer.menu_hint_short')}</div>
    {/if}

    {#if menuOpen}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <div class="sv-backdrop" on:click={() => setMenuOpen(false)}></div>
        <aside class="sv-menu" aria-label={$t('stream_viewer.menu_title')}>
            <header class="sv-menu-header">
                <div class="sv-menu-title">
                    <span class="mp-pip-live-badge" style="position: static;">{$t('multiplayer.live_badge')}</span>
                    <div>
                        <div class="sv-menu-name">{watchingPeerName}</div>
                        <div class="sv-menu-paused">{$t('stream_viewer.inputs_paused')}</div>
                    </div>
                </div>
                <button type="button" class="sv-icon-btn" aria-label={$t('stream_viewer.back_to_game')} on:click={() => setMenuOpen(false)}>
                    <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true"><path fill="currentColor" d="M18.3 5.71 12 12l6.3 6.29-1.41 1.42L10.59 13.4 4.3 19.71 2.89 18.3 9.17 12 2.89 5.71 4.3 4.29l6.29 6.3 6.3-6.3z"/></svg>
                </button>
            </header>

            {#if $hasRemoteFrame}
                {@const latColor = $telemetry.totalMs < 25 ? 'ok' : $telemetry.totalMs <= 50 ? 'warn' : 'bad'}
                <div class="sv-stats">
                    <div><span>{$t('game_page.remote_play.diag.latency')}</span><strong class={latColor}>{$telemetry.totalMs.toFixed(0)} ms</strong></div>
                    <div><span>FPS</span><strong>{$telemetry.fps}</strong></div>
                    <div title={$t('game_page.remote_play.diag.network_title')}><span>{$t('game_page.remote_play.diag.network')}</span><strong>{$telemetry.netMs.toFixed(1)} ms</strong></div>
                    <div title={$t('game_page.remote_play.diag.decode_title')}><span>{$t('game_page.remote_play.diag.decode')}</span><strong>{$telemetry.decodeMs.toFixed(1)} ms</strong></div>
                    <div><span>{$t('stream_viewer.frame_size')}</span><strong>{$telemetry.frameKb} KB</strong></div>
                    <div title={$t('stream_viewer.received_resolution_title')}><span>{$t('stream_viewer.received_resolution')}</span><strong>{$telemetry.frameW > 0 ? `${$telemetry.frameW}×${$telemetry.frameH}` : '–'}</strong></div>
                    <div title={$t('game_page.remote_play.diag.transfer_title')}><span>{$t('game_page.remote_play.diag.transfer')}</span><strong>{$telemetry.burstMs.toFixed(1)} ms</strong></div>
                    <div><span>{$t('stream_viewer.session_time')}</span><strong>{sessionStartedAt !== null ? formatDuration(clockNow - sessionStartedAt) : '--:--'}</strong></div>
                    <div><span>{$t('game_page.remote_play.diag.p2p_status')}</span><strong class={p2pStatus === 'direct' ? 'ok' : 'warn'}>{$t(`game_page.remote_play.diag.p2p_${p2pStatus}`)}</strong></div>
                    {#if wifiStatus?.wifi}
                        <div title={$t('stream_viewer.wifi_title')}><span>{$t('stream_viewer.wifi')}</span><strong class={wifiSlow || wifiWeak ? 'warn' : 'ok'}>{wifiStatus.band ? `${wifiStatus.band.replace('.', ',')} GHz` : '–'}{wifiStatus.signalDbm !== null ? ` · ${wifiStatus.signalDbm} dBm` : ''}</strong></div>
                    {/if}
                </div>
                {#if p2pStatus === 'direct' && peerEndpoint}
                    <p class="sv-note sv-mono">{$t('stream_viewer.p2p_peer_address', { values: { address: peerEndpoint } })}</p>
                {/if}
                {#if p2pStatus === 'direct' && ownCandidates.length > 0}
                    <p class="sv-note sv-mono">{$t('stream_viewer.p2p_own_addresses', { values: { addresses: ownCandidates.join(', ') } })}</p>
                {/if}
                {#if p2pStatus === 'relay'}
                    <p class="sv-note warn">{$t('stream_viewer.relay_hint')}</p>
                {/if}
                {#if wifiSlow}
                    <p class="sv-note warn">{$t('stream_viewer.wifi_24_hint')}</p>
                {:else if wifiWeak}
                    <p class="sv-note warn">{$t('stream_viewer.wifi_weak_hint')}</p>
                {/if}
                {#if wifiStatus?.wifi && wifiStatus.optimization === 'not_authorized'}
                    <p class="sv-note warn">{$t('stream_viewer.wifi_not_authorized')}</p>
                    {#if wifiAllowState === 'done'}
                        <p class="sv-note">{$t('stream_viewer.wifi_allow_done')}</p>
                    {:else}
                        <button type="button" class="sv-btn" disabled={wifiAllowState === 'busy'} on:click={allowWifiTuning}>{$t('stream_viewer.wifi_allow')}</button>
                        {#if wifiAllowState === 'failed'}
                            <p class="sv-note warn">{$t('stream_viewer.wifi_allow_failed')}</p>
                        {/if}
                    {/if}
                {:else if wifiStatus?.wifi && wifiStatus.optimization === 'no_network_manager'}
                    <p class="sv-note">{$t('stream_viewer.wifi_no_nm')}</p>
                {/if}
                <p class="sv-note">{$t('stream_viewer.stats_explained')}</p>
                <label class="sv-toggle">
                    <input type="checkbox" checked={statsPinned} on:change={(e) => setStatsPinned(e.currentTarget.checked)} />
                    <span>{$t('stream_viewer.pin_stats')}</span>
                </label>
                <button type="button" class="sv-btn" title={$t('stream_viewer.open_logs_hint')} on:click={() => invoke('open_stream_log_dir').catch(() => {})}>
                    {$t('stream_viewer.open_logs')}
                </button>
            {/if}

            {#if remotePlay}
                <section class="sv-section">
                    <h3>{$t('stream_viewer.section_picture')}</h3>
                    {#if $renderCodec}
                        <div class="sv-codec-now">{$t('stream_viewer.current_codec')}: <strong>{$renderCodec === 'h264' ? 'H.264' : 'MJPEG'}</strong></div>
                    {/if}
                    {#if $renderCodec === 'h264'}
                        <label class="sv-field">
                            <span>{$t('stream_viewer.h264_quality')}</span>
                            <select
                                    class="mp-select"
                                    value={autoQuality ? 'auto' : h264Qp > 0 ? `qp:${h264Qp}` : `br:${streamBitrateKbps}`}
                                    disabled={codecSwitching}
                                    on:change={(e) => changeH264Quality((e.currentTarget as HTMLSelectElement).value)}
                            >
                                <option value="auto">{$t('stream_viewer.quality_auto')}</option>
                                <optgroup label={$t('stream_viewer.h264_group_qp')}>
                                    {#each H264_QP_LEVELS as qp}
                                        <option value={`qp:${qp}`}>{$t(`stream_viewer.h264_qp_${qp}`)}</option>
                                    {/each}
                                </optgroup>
                                <optgroup label={$t('stream_viewer.h264_group_bitrate')}>
                                    {#each H264_BITRATES as kbps}
                                        <option value={`br:${kbps}`}>{$t('stream_viewer.h264_bitrate_option', { values: { mbit: kbps / 1000 } })}</option>
                                    {/each}
                                </optgroup>
                            </select>
                        </label>
                        <p class="sv-note">{autoQuality ? $t('stream_viewer.auto_hint', { values: { value: `${(autoKbps / 1000).toFixed(1)} Mbit/s` } }) : h264Qp > 0 ? $t('stream_viewer.h264_qp_hint') : $t('stream_viewer.h264_bitrate_hint')}</p>
                    {:else}
                        <label class="sv-field">
                            <span>{$t('stream_viewer.compression')}</span>
                            <select
                                    class="mp-select"
                                    value={autoQuality ? 'auto' : String(jpegQuality)}
                                    on:change={(e) => changeJpegCompression((e.currentTarget as HTMLSelectElement).value)}
                            >
                                <option value="auto">{$t('stream_viewer.quality_auto')}</option>
                                {#each JPEG_QUALITY_LEVELS as q}
                                    <option value={String(q)}>{$t(`stream_viewer.compression_${q}`)}</option>
                                {/each}
                            </select>
                        </label>
                        <label class="sv-toggle">
                            <input type="checkbox" checked={chroma444} on:change={(e) => changePicturePrefs({ c444: e.currentTarget.checked })} />
                            <span>{$t('stream_viewer.chroma_444')}</span>
                        </label>
                        <p class="sv-note">{autoQuality ? $t('stream_viewer.auto_hint', { values: { value: `q${autoJpegQ}` } }) : $t('stream_viewer.picture_hint')}</p>
                    {/if}
                    <label class="sv-field">
                        <span>{$t('stream_viewer.resolution')}</span>
                        <select
                                class="mp-select"
                                value={maxRes}
                                on:change={(e) => changePicturePrefs({ res: (e.currentTarget as HTMLSelectElement).value })}
                        >
                            {#each RESOLUTION_CAPS as r}
                                {@const wh = r.split('x')}
                                <option value={r}>{r === 'full' ? $t('stream_viewer.resolution_full') : $t('stream_viewer.resolution_cap', { values: { w: wh[0], h: wh[1] } })}</option>
                            {/each}
                        </select>
                    </label>
                    <label class="sv-field">
                        <span>{$t('stream_viewer.max_fps')}</span>
                        <select
                                class="mp-select"
                                value={String(maxFps)}
                                on:change={(e) => changePicturePrefs({ fps: Number((e.currentTarget as HTMLSelectElement).value) })}
                        >
                            {#each FPS_LEVELS as f}
                                <option value={String(f)}>{f === 0 ? $t('stream_viewer.max_fps_unlimited') : `${f} FPS`}</option>
                            {/each}
                        </select>
                    </label>
                    <StreamCodecSetting switching={codecSwitching} onChange={(c) => requestCodec(c)} />
                </section>
            {/if}

            <section class="sv-section">
                <h3>{$t('stream_viewer.section_controls')}</h3>
                {#if remotePlay}
                    <label class="sv-toggle">
                        <input type="checkbox" checked={$sharingInputs} on:change={() => session.toggleInputSharing()} />
                        <span>{$t('stream_viewer.share_inputs')}</span>
                    </label>
                    <StreamInputSettings />
                {:else}
                    <p class="sv-note">{$t('stream_viewer.streamer_decides_inputs')}</p>
                {/if}
                {#each INPUT_KINDS as kind}
                    <label class="sv-toggle">
                        <input type="checkbox" checked={$localInputs[kind]} on:change={() => toggleLocalInput(kind)} />
                        <span>
                            {$t(`stream_viewer.input_${kind}`)}
                            <kbd class="sv-kbd">{$t(`stream_viewer.hotkey_${kind}`)}</kbd>
                            {#if !$permissions[kind]}<span class="sv-note warn"> {$t('stream_viewer.input_not_allowed')}</span>{/if}
                        </span>
                    </label>
                {/each}
                <button type="button" class="sv-btn" on:click={() => showControllerBindModal = true}>
                    {$t('multiplayer.controller.configure')}
                </button>
            </section>

            <section class="sv-section">
                <h3>{$t('stream_viewer.section_audio')}</h3>
                <label class="sv-field">
                    <span>{$t('multiplayer.stream_viewer_volume')} ({viewerStreamVolume}%)</span>
                    <input type="range" min="0" max="200" step="5" class="mp-peer-vol-slider" bind:value={viewerStreamVolume} on:input={handleViewerVolumeChange} />
                </label>
            </section>

            <div class="sv-menu-footer">
                <button type="button" class="sv-btn" on:click={onToggleFullscreen}>
                    {isFullscreen ? $t('multiplayer.exit_fullscreen') : $t('multiplayer.fullscreen')} <kbd>F11</kbd>
                </button>
                <button type="button" class="sv-btn primary" on:click={() => setMenuOpen(false)}>
                    {$t('stream_viewer.back_to_game')} <kbd>Esc</kbd>
                </button>
                <button type="button" class="sv-btn danger" on:click={onClose}>
                    {$t('stream_viewer.end_stream')}
                </button>
                <p class="sv-note">{$t('stream_viewer.menu_hint')}</p>
            </div>
        </aside>
    {/if}
</div>

{#if showControllerBindModal}
    <ControllerBindModal hostPlayers={remotePlay ? null : hostPadPlayers} on:close={() => showControllerBindModal = false} />
{/if}

<style>
    .sv-root {
        position: relative;
        width: 100%;
        /* Windowed: leave room for Fream's 32px title bar; fullscreen hides it (see multiplayer.css). */
        height: calc(100vh - 32px);
        background: #000;
        color: #e2e8f0;
        overflow: hidden;
    }
    :global(body.fream-stream-fullscreen) .sv-root {
        height: 100vh;
    }
    .sv-stage {
        position: absolute;
        inset: 0;
    }
    .sv-cursor-hidden {
        cursor: none;
    }

    /* Waiting screen */
    .sv-waiting {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 10px;
        padding: 24px;
        text-align: center;
    }
    .sv-waiting-title { font-size: 16px; font-weight: 600; }
    .sv-waiting-sub { font-size: 13px; color: #94a3b8; }
    .sv-spinner {
        width: 34px;
        height: 34px;
        border-radius: 50%;
        border: 3px solid rgba(148, 163, 184, 0.25);
        border-top-color: #38bdf8;
        animation: sv-spin 0.9s linear infinite;
    }
    @keyframes sv-spin { to { transform: rotate(360deg); } }
    .sv-diag {
        display: grid;
        grid-template-columns: auto auto;
        gap: 4px 14px;
        margin: 12px 0 0;
        padding: 12px 16px;
        border-radius: 10px;
        background: rgba(15, 23, 42, 0.75);
        border: 1px solid rgba(148, 163, 184, 0.15);
        font-size: 12px;
        text-align: left;
        max-width: min(560px, 92vw);
    }
    .sv-diag dt { color: #94a3b8; }
    .sv-diag dd { margin: 0; font-weight: 600; word-break: break-word; }

    .ok { color: #34d399; }
    .warn { color: #fbbf24; }
    .bad { color: #f87171; }

    /* Floating menu button: subtle, but big enough to hit on a touch screen */
    .sv-menu-fab {
        position: absolute;
        top: calc(10px + env(safe-area-inset-top, 0px));
        right: 10px;
        z-index: 60;
        width: 42px;
        height: 42px;
        border-radius: 50%;
        border: 1px solid rgba(255, 255, 255, 0.14);
        background: rgba(15, 23, 42, 0.35);
        color: rgba(255, 255, 255, 0.7);
        display: flex;
        align-items: center;
        justify-content: center;
        cursor: pointer;
        opacity: 0.45;
        transition: opacity 0.15s, background 0.15s;
        backdrop-filter: blur(4px);
    }
    .sv-menu-fab:hover,
    .sv-menu-fab:focus-visible {
        opacity: 1;
        background: rgba(15, 23, 42, 0.8);
    }

    .sv-stats-overlay {
        position: absolute;
        top: calc(10px + env(safe-area-inset-top, 0px));
        left: 10px;
        z-index: 55;
        display: flex;
        flex-wrap: wrap;
        gap: 4px 10px;
        /* One line; wraps only when it does not fit next to the menu button / relay chip on the right. */
        max-width: calc(100vw - 140px);
        padding: 5px 10px;
        border-radius: 8px;
        background: rgba(15, 23, 42, 0.45);
        border: 1px solid rgba(148, 163, 184, 0.15);
        font-family: monospace;
        font-size: 11px;
        color: rgba(226, 232, 240, 0.85);
        pointer-events: none;
    }
    .sv-stats-overlay span {
        white-space: nowrap;
    }
    /* Fixed-width number (monospace font: 1ch = one digit), right-aligned. */
    .sv-num {
        display: inline-block;
        min-width: calc(var(--digits, 4) * 1ch);
        text-align: right;
        font-weight: inherit;
        font-variant-numeric: tabular-nums;
    }

    .sv-canvas {
        width: 100%;
        height: 100%;
        object-fit: contain;
    }
    .sv-latency-chip {
        position: absolute;
        top: calc(10px + env(safe-area-inset-top, 0px));
        left: 10px;
        z-index: 55;
        padding: 4px 10px;
        border-radius: 999px;
        background: rgba(15, 23, 42, 0.5);
        border: 1px solid rgba(148, 163, 184, 0.15);
        font-family: monospace;
        font-size: 12px;
        color: rgba(226, 232, 240, 0.85);
        pointer-events: none;
    }
    .sv-input-notice {
        position: absolute;
        bottom: 24px;
        left: 50%;
        transform: translateX(-50%);
        z-index: 65;
        padding: 8px 16px;
        border-radius: 999px;
        background: rgba(15, 23, 42, 0.88);
        border: 1px solid rgba(148, 163, 184, 0.25);
        font-size: 13px;
        color: #e2e8f0;
        pointer-events: none;
        white-space: nowrap;
    }
    .sv-kbd {
        margin-left: 6px;
        font-size: 10px;
        padding: 1px 5px;
        border-radius: 4px;
        border: 1px solid rgba(255, 255, 255, 0.2);
        color: #94a3b8;
        font-family: inherit;
    }
    .sv-codec-error {
        position: absolute;
        bottom: 16px;
        left: 50%;
        transform: translateX(-50%);
        z-index: 56;
        max-width: 90vw;
        padding: 8px 14px;
        border-radius: 8px;
        background: rgba(127, 29, 29, 0.85);
        color: #fecaca;
        font-size: 12px;
    }

    .sv-hint {
        position: absolute;
        top: 16px;
        left: 50%;
        transform: translateX(-50%);
        z-index: 55;
        padding: 6px 12px;
        border-radius: 999px;
        background: rgba(15, 23, 42, 0.8);
        border: 1px solid rgba(148, 163, 184, 0.2);
        font-size: 12px;
        color: #cbd5e1;
        pointer-events: none;
    }

    /* Side menu */
    .sv-chips {
        position: absolute;
        top: calc(18px + env(safe-area-inset-top, 0px));
        right: 62px;
        z-index: 60;
        display: flex;
        gap: 6px;
        pointer-events: none;
    }
    .sv-chip {
        pointer-events: auto;
        padding: 4px 10px;
        border-radius: 999px;
        font-size: 11px;
        font-weight: 600;
        color: #fbbf24;
        background: rgba(15, 23, 42, 0.6);
        border: 1px solid rgba(251, 191, 36, 0.4);
    }
    .sv-note.warn { color: #fbbf24; }
    .sv-backdrop {
        position: absolute;
        inset: 0;
        z-index: 70;
        background: rgba(0, 0, 0, 0.35);
    }
    .sv-menu {
        position: absolute;
        top: 0;
        right: 0;
        bottom: 0;
        z-index: 80;
        width: min(360px, 100vw);
        display: flex;
        flex-direction: column;
        gap: 14px;
        padding: 16px;
        overflow-y: auto;
        background: rgba(13, 17, 26, 0.96);
        border-left: 1px solid rgba(148, 163, 184, 0.15);
        box-shadow: -12px 0 32px rgba(0, 0, 0, 0.45);
    }
    .sv-menu-header {
        display: flex;
        align-items: flex-start;
        justify-content: space-between;
        gap: 10px;
    }
    .sv-menu-title { display: flex; align-items: center; gap: 10px; min-width: 0; }
    .sv-menu-name { font-weight: 700; font-size: 14px; overflow: hidden; text-overflow: ellipsis; }
    .sv-menu-paused { font-size: 11px; color: #fbbf24; }
    .sv-icon-btn {
        flex-shrink: 0;
        width: 32px;
        height: 32px;
        border-radius: 8px;
        border: 1px solid rgba(255, 255, 255, 0.12);
        background: #1b202e;
        color: #e2e8f0;
        cursor: pointer;
    }

    .sv-stats {
        display: grid;
        grid-template-columns: repeat(3, 1fr);
        gap: 8px;
    }
    .sv-stats strong {
        font-variant-numeric: tabular-nums;
    }
    .sv-stats div {
        display: flex;
        flex-direction: column;
        gap: 2px;
        padding: 8px;
        border-radius: 8px;
        background: rgba(30, 41, 59, 0.55);
    }
    .sv-stats span { font-size: 10px; color: #94a3b8; text-transform: uppercase; letter-spacing: 0.03em; }
    .sv-stats strong { font-size: 13px; font-family: monospace; }

    .sv-mono {
        font-family: monospace;
        overflow-wrap: anywhere;
    }

    .sv-section {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding-top: 12px;
        border-top: 1px solid rgba(148, 163, 184, 0.12);
    }
    .sv-section h3 {
        margin: 0;
        font-size: 11px;
        font-weight: 700;
        letter-spacing: 0.06em;
        text-transform: uppercase;
        color: #94a3b8;
    }
    .sv-field {
        display: flex;
        flex-direction: column;
        gap: 6px;
        font-size: 12px;
        color: #cbd5e1;
    }
    .sv-field :global(select),
    .sv-field input[type='range'] { width: 100%; }
    .sv-toggle {
        display: flex;
        align-items: center;
        gap: 10px;
        font-size: 13px;
        cursor: pointer;
    }
    .sv-toggle input { width: 18px; height: 18px; accent-color: #10b981; }

    .sv-btn {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        gap: 8px;
        width: 100%;
        min-height: 38px;
        padding: 8px 12px;
        border-radius: 8px;
        border: 1px solid rgba(255, 255, 255, 0.12);
        background: #1b202e;
        color: #e2e8f0;
        font-size: 13px;
        font-weight: 600;
        cursor: pointer;
        transition: background 0.15s, border-color 0.15s;
    }
    .sv-btn:hover:not(:disabled) { background: #232a3b; border-color: rgba(255, 255, 255, 0.2); }
    .sv-btn:disabled { opacity: 0.55; cursor: not-allowed; }
    .sv-btn.primary { background: #0e7490; border-color: #0891b2; }
    .sv-btn.primary:hover { background: #0891b2; }
    .sv-btn.danger { background: rgba(239, 68, 68, 0.15); border-color: rgba(239, 68, 68, 0.45); color: #fca5a5; }
    .sv-btn.danger:hover { background: rgba(239, 68, 68, 0.28); }
    .sv-btn kbd {
        font-size: 10px;
        padding: 1px 5px;
        border-radius: 4px;
        border: 1px solid rgba(255, 255, 255, 0.2);
        color: #94a3b8;
        font-family: inherit;
    }

    .sv-menu-footer {
        margin-top: auto;
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding-top: 12px;
        border-top: 1px solid rgba(148, 163, 184, 0.12);
    }
    .sv-note { margin: 0; font-size: 11px; line-height: 1.4; color: #94a3b8; }
    .sv-codec-now { font-size: 12px; color: #94a3b8; }
    .sv-codec-now strong { color: #e2e8f0; }
</style>
