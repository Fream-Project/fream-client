<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { invoke } from '@tauri-apps/api/core';
    import { StreamClientSession } from '#lib/stream/streamClient.ts';
    import { LOCAL_PREVIEW_ID } from '#lib/api/multiplayer.ts';

    /**
     * The streamer's own picture, screen sharing in a call: exactly the frames the viewers get, MJPEG or H.264,
     * through the local viewer WebSocket, without sound
     */
    export let wsPort: number = 0;
    export let alt: string;
    export let placeholder: string;

    let session: StreamClientSession;
    let activeBlobUrl: StreamClientSession['activeBlobUrl'];
    let hasRemoteFrame: StreamClientSession['hasRemoteFrame'];
    let renderCodec: StreamClientSession['renderCodec'];
    let canvasElement: HTMLCanvasElement | null = null;

    $: if (session && wsPort > 0) session.updateWsPort(wsPort);

    onMount(() => {
        invoke('set_stream_self_view', { enabled: true, audio: false }).catch(() => {});
        session = new StreamClientSession(LOCAL_PREVIEW_ID, wsPort, null);
        activeBlobUrl = session.activeBlobUrl;
        hasRemoteFrame = session.hasRemoteFrame;
        renderCodec = session.renderCodec;
        session.attachCanvas(canvasElement);
        if (wsPort > 0) session.start();
    });

    onDestroy(() => {
        invoke('set_stream_self_view', { enabled: false, audio: false }).catch(() => {});
        session?.stop();
    });
</script>

<img
        src={$activeBlobUrl}
        on:load={(e) => session.onFrameRendered(e.currentTarget as HTMLImageElement)}
        on:error={() => session.onFrameRendered()}
        style="display: {$hasRemoteFrame && $renderCodec !== 'h264' ? 'block' : 'none'};"
        {alt}
        draggable="false"
/>
<canvas bind:this={canvasElement} class="lsp-canvas" style="display: {$hasRemoteFrame && $renderCodec === 'h264' ? 'block' : 'none'};"></canvas>
{#if !$hasRemoteFrame}
    <div class="mp-pip-placeholder">{placeholder}</div>
{/if}

<style>
    .lsp-canvas {
        width: 100%;
        height: 100%;
        object-fit: contain;
    }
</style>
