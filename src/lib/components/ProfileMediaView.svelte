<script lang="ts">
    import { t } from 'svelte-i18n';
    import { loopVideo, releaseMedia } from '#lib/videoLoop.ts';

    /**
     * A profile background: image, also animated PNG or video, WEBM / MP4. Videos loop muted and are streamed by
     * the backend, range requests, so they start before they are fully loaded. Looping uses `loopVideo`, never the
     * `loop` attribute, froze WebKitGTK, see there. Videos get a sound control:
     * `overlay` shows it when hovering the media, cards, `corner` keeps a small one fixed in the bottom right
     * corner of the window, page background lying behind the content, `none` hides it
     */
    let {
        source,
        soundControl = 'overlay',
        play = true
    }: {
        source: { url: string; mimeType: string } | null;
        soundControl?: 'overlay' | 'corner' | 'none';
        /**
         * false: videos only show a still frame, thumbnails, several running videos are expensive
         */
        play?: boolean;
    } = $props();

    /**
     * Moves the window-corner sound control into <body>, inside the page background, sticky layer, z-index 0 its
     * z-index only counted within that layer: the profile content, z-index 1 covered it and it was not clickable
     * @param node: HTMLElement
     * @param enabled: boolean
     */
    function toBody(node: HTMLElement, enabled: boolean) {
        if (enabled) document.body.appendChild(node);
        return {
            destroy() {
                if (enabled) node.remove();
            }
        };
    }

    let muted = $state(true);
    let volume = $state(0.5);
    let failed = $state<string | null>(null);

    const isVideo = $derived(!!source && source.mimeType.startsWith('video/'));
    const visible = $derived(source && source.url !== failed ? source : null);

    /**
     * Mutes or unmutes
     */
    function toggleMute() {
        muted = !muted;
        if (!muted && volume === 0) volume = 0.5;
    }

    /**
     * Sets the volume
     * @param e: Event event
     */
    function onVolumeInput(e: Event) {
        volume = Number((e.currentTarget as HTMLInputElement).value);
        muted = volume === 0;
    }
</script>

{#if visible}
    <div class="pmv">
        {#key visible.url}
            {#if isVideo}
                <!-- svelte-ignore a11y_media_has_caption -->
                {#if play}
                    <video
                            class="pmv-media"
                            src={visible.url}
                            autoplay
                            playsinline
                            preload="metadata"
                            bind:muted
                            bind:volume
                            use:loopVideo
                            use:releaseMedia
                            onerror={() => (failed = visible.url)}
                    ></video>
                {:else}
                    <video
                            class="pmv-media"
                            src="{visible.url}#t=0.1"
                            muted
                            playsinline
                            preload="metadata"
                            use:releaseMedia
                            onerror={() => (failed = visible.url)}
                    ></video>
                {/if}
            {:else}
                <img class="pmv-media" src={visible.url} alt="" onerror={() => (failed = visible.url)} />
            {/if}
        {/key}

        {#if isVideo && play && soundControl !== 'none'}
            <div class="pmv-sound-slot">
                <div class="pmv-sound" class:corner={soundControl === 'corner'} use:toBody={soundControl === 'corner'}>
                    <button
                            type="button"
                            class="pmv-mute"
                            onclick={toggleMute}
                            title={muted ? $t('profile_media.unmute') : $t('profile_media.mute')}
                            aria-label={muted ? $t('profile_media.unmute') : $t('profile_media.mute')}
                    >
                        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <path d="M11 5L6 9H3v6h3l5 4V5z" fill="currentColor" stroke="none"/>
                            {#if muted}
                                <path d="M17 9l5 6M22 9l-5 6"/>
                            {:else}
                                <path d="M15.5 8.5a5 5 0 0 1 0 7"/>
                                <path d="M18.5 5.5a9 9 0 0 1 0 13"/>
                            {/if}
                        </svg>
                    </button>
                    <input
                            class="pmv-volume"
                            type="range"
                            min="0"
                            max="1"
                            step="0.05"
                            value={muted ? 0 : volume}
                            oninput={onVolumeInput}
                            aria-label={$t('profile_media.volume')}
                    />
                </div>
            </div>
        {/if}
    </div>
{/if}

<style>
    .pmv {
        position: absolute;
        inset: 0;
        overflow: hidden;
    }

    .pmv-media {
        width: 100%;
        height: 100%;
        object-fit: cover;
        display: block;
    }

    .pmv-sound-slot {
        display: contents;
    }

    .pmv-sound {
        position: absolute;
        right: 8px;
        bottom: 8px;
        display: flex;
        align-items: center;
        gap: 6px;
        padding: 4px 6px;
        background: rgba(10, 12, 16, 0.65);
        border-radius: 999px;
        opacity: 0;
        transition: opacity 0.15s ease;
        z-index: 2;
    }

    /* Card: control shows while the card is hovered. */
    .pmv:hover .pmv-sound {
        opacity: 1;
    }

    /* Page background: the background lies behind the content, so the control sits in the window corner. */
    .pmv-sound.corner {
        position: fixed;
        right: 20px;
        bottom: 56px;
        opacity: 0.55;
        z-index: 20;
    }

    .pmv-sound.corner:hover {
        opacity: 1;
    }

    .pmv-mute {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 26px;
        height: 26px;
        margin: 0;
        padding: 0;
        background: transparent;
        border: none;
        border-radius: 50%;
        color: #ffffff;
        cursor: pointer;
    }

    .pmv-mute:hover {
        background: rgba(255, 255, 255, 0.12);
    }

    /* The volume slider unfolds when the control is hovered. */
    .pmv-volume {
        width: 0;
        opacity: 0;
        margin: 0;
        transition: width 0.15s ease, opacity 0.15s ease;
        accent-color: #66c0f4;
        cursor: pointer;
    }

    .pmv-sound:hover .pmv-volume,
    .pmv-sound:focus-within .pmv-volume {
        width: 80px;
        opacity: 1;
    }
</style>
