<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { t } from 'svelte-i18n';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import { StreamClientSession } from '#lib/stream/streamClient.ts';
    import { setWatchingStream } from '#lib/api/multiplayer.ts';

    /**
     * Remote Play host: shows the own outgoing stream, exactly what the viewer receives with its sound, only
     * volume, fullscreen and close, no inputs, no picture settings, those belong to the viewer
     */
    export let peerId: string;
    export let title: string;
    export let wsPort: number = 0;
    export let isFullscreen: boolean;
    export let onClose: () => void;
    export let onToggleFullscreen: () => void;

    let session: StreamClientSession;
    let activeBlobUrl: StreamClientSession['activeBlobUrl'];
    let hasRemoteFrame: StreamClientSession['hasRemoteFrame'];
    let renderCodec: StreamClientSession['renderCodec'];
    let canvasElement: HTMLCanvasElement | null = null;
    let imgElement: HTMLImageElement | null = null;
    let rootElement: HTMLDivElement | null = null;
    let volume = 100;
    let controlsVisible = true;
    let hideTimer: ReturnType<typeof setTimeout> | null = null;
    let unlistenStopped: UnlistenFn | null = null;
    let unlistenCursor: UnlistenFn | null = null;

    /**
     * The viewer's mouse cursor, the picture contains none: its position comes from the viewer's absolute mouse
     * input, 0..1 of the picture. Hidden after `CURSOR_IDLE_MS` without movement, like on the viewer
     */
    const CURSOR_IDLE_MS = 20000;
    let viewerCursor: { x: number; y: number } | null = null;
    let viewerCursorTimer: ReturnType<typeof setTimeout> | null = null;

    /**
     * The picture's rectangle inside the window, `object-fit: contain` letterboxes it
     * @return object
     */
    function pictureRect(): { left: number; top: number; width: number; height: number } | null {
        if (!rootElement) return null;
        const h264 = $renderCodec === 'h264';
        const w = h264 ? canvasElement?.width ?? 0 : imgElement?.naturalWidth ?? 0;
        const h = h264 ? canvasElement?.height ?? 0 : imgElement?.naturalHeight ?? 0;
        const box = rootElement.getBoundingClientRect();
        if (w <= 0 || h <= 0 || box.width <= 0 || box.height <= 0) return null;
        const scale = Math.min(box.width / w, box.height / h);
        return { left: (box.width - w * scale) / 2, top: (box.height - h * scale) / 2, width: w * scale, height: h * scale };
    }

    /**
     * Shows the viewer cursor
     * @param nx: number x 0 to 1
     * @param ny: number y 0 to 1
     */
    function showViewerCursor(nx: number, ny: number) {
        const r = pictureRect();
        if (!r) return;
        viewerCursor = { x: r.left + nx * r.width, y: r.top + ny * r.height };
        if (viewerCursorTimer) clearTimeout(viewerCursorTimer);
        viewerCursorTimer = setTimeout(() => { viewerCursor = null; }, CURSOR_IDLE_MS);
    }

    $: if (session && wsPort > 0) session.updateWsPort(wsPort);

    /**
     * Shows the controls for a moment
     */
    function showControls() {
        controlsVisible = true;
        if (hideTimer) clearTimeout(hideTimer);
        hideTimer = setTimeout(() => { controlsVisible = false; }, 2500);
    }

    /**
     * Applies the volume
     */
    function changeVolume() {
        setWatchingStream(peerId, volume / 100).catch(() => {});
    }

    /**
     * Closes on Escape
     * @param e: KeyboardEvent event
     */
    function onKeyDown(e: KeyboardEvent) {
        if (e.code === 'F11') {
            e.preventDefault();
            onToggleFullscreen();
        } else if (e.code === 'Escape' && isFullscreen) {
            onToggleFullscreen();
        }
    }

    onMount(async () => {
        session = new StreamClientSession(peerId, wsPort, null);
        activeBlobUrl = session.activeBlobUrl;
        hasRemoteFrame = session.hasRemoteFrame;
        renderCodec = session.renderCodec;
        session.attachCanvas(canvasElement);
        if (wsPort > 0) session.start();
        showControls();
        // The session ended, game closed or the viewer stopped: nothing left to show
        unlistenStopped = await listen('fream://remote-play-stopped', () => onClose());
        unlistenCursor = await listen<{ x: number; y: number }>('fream://viewer-cursor', (e) => showViewerCursor(e.payload.x, e.payload.y));
    });

    onDestroy(() => {
        unlistenStopped?.();
        unlistenCursor?.();
        if (hideTimer) clearTimeout(hideTimer);
        if (viewerCursorTimer) clearTimeout(viewerCursorTimer);
        session?.stop();
    });
</script>

<svelte:window on:keydown={onKeyDown} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="ssv" class:idle={!controlsVisible} on:mousemove={showControls} bind:this={rootElement}>
    <img
            bind:this={imgElement}
            src={$activeBlobUrl}
            on:load={(e) => session.onFrameRendered(e.currentTarget as HTMLImageElement)}
            on:error={() => session.onFrameRendered()}
            style="display: {$hasRemoteFrame && $renderCodec !== 'h264' ? 'block' : 'none'};"
            alt={title}
            draggable="false"
    />
    <canvas bind:this={canvasElement} style="display: {$hasRemoteFrame && $renderCodec === 'h264' ? 'block' : 'none'};"></canvas>
    {#if !$hasRemoteFrame}
        <div class="ssv-waiting">{$t('multiplayer.waiting_for_video')}</div>
    {/if}
    {#if viewerCursor && $hasRemoteFrame}
        <svg class="ssv-cursor" style="left: {viewerCursor.x}px; top: {viewerCursor.y}px;" viewBox="0 0 16 24" width="16" height="24" aria-hidden="true">
            <path d="M1 1 L1 19 L5.5 14.5 L8.5 22 L11.5 20.8 L8.5 13.5 L14.5 13.5 Z" fill="#fff" stroke="#000" stroke-width="1.2" stroke-linejoin="round" />
        </svg>
    {/if}

    <div class="ssv-bar" class:hidden={!controlsVisible}>
        <span class="ssv-title">{title}</span>
        <label class="ssv-volume">
            <span>{$t('multiplayer.stream_viewer_volume')}</span>
            <input type="range" min="0" max="200" step="5" bind:value={volume} on:input={changeVolume} />
            <span class="ssv-volume-value">{volume}%</span>
        </label>
        <button type="button" class="ssv-btn" on:click={onToggleFullscreen}>
            {isFullscreen ? $t('multiplayer.exit_fullscreen') : $t('multiplayer.fullscreen')}
        </button>
        <button type="button" class="ssv-btn" on:click={onClose}>{$t('game_page.remote_play.self_view_close')}</button>
    </div>
</div>

<style>
    .ssv {
        position: relative;
        width: 100%;
        /* Windowed: below Fream's own 32px title bar; fullscreen hides it (like the stream viewer). */
        height: calc(100vh - 32px);
        background: #000;
        display: flex;
        align-items: center;
        justify-content: center;
        overflow: hidden;
    }
    :global(body.fream-stream-fullscreen) .ssv {
        height: 100vh;
    }
    .ssv.idle {
        cursor: none;
    }
    .ssv img,
    .ssv canvas {
        width: 100%;
        height: 100%;
        object-fit: contain;
    }
    .ssv-cursor {
        position: absolute;
        pointer-events: none;
        z-index: 2;
    }
    .ssv-waiting {
        color: #94a3b8;
        font-size: 14px;
    }
    .ssv-bar {
        position: absolute;
        left: 50%;
        bottom: 16px;
        transform: translateX(-50%);
        display: flex;
        align-items: center;
        gap: 12px;
        max-width: calc(100vw - 32px);
        padding: 8px 12px;
        border-radius: 10px;
        background: rgba(15, 23, 42, 0.85);
        color: #e2e8f0;
        font-size: 13px;
        transition: opacity 0.2s;
    }
    .ssv-bar.hidden {
        opacity: 0;
        pointer-events: none;
    }
    .ssv-title {
        font-weight: 600;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
        max-width: 240px;
    }
    .ssv-volume {
        display: flex;
        align-items: center;
        gap: 6px;
    }
    .ssv-volume-value {
        min-width: 3.5em;
        text-align: right;
        font-variant-numeric: tabular-nums;
    }
    .ssv-btn {
        padding: 6px 12px;
        border: 1px solid rgba(148, 163, 184, 0.35);
        border-radius: 6px;
        background: rgba(30, 41, 59, 0.9);
        color: inherit;
        cursor: pointer;
        white-space: nowrap;
    }
    .ssv-btn:hover {
        background: rgba(51, 65, 85, 0.95);
    }
</style>
