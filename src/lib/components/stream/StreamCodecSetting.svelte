<script lang="ts">
    import { t } from 'svelte-i18n';
    import { loadStreamCodec, saveStreamCodec, canDecodeH264, clearH264DecodeFailed, type StreamCodec } from '#lib/stream/codecPrefs.ts';

    /**
     * Settings page: the change applies to the next session started from THIS device
     */
    export let showNextSessionNote = false;
    /**
     * Stream menu: called after a change, so the running stream can be switched live
     */
    export let onChange: ((codec: StreamCodec) => void) | null = null;
    /**
     * Stream menu: a live switch is in progress
     */
    export let switching = false;

    let codec: StreamCodec = loadStreamCodec();
    let h264Supported = canDecodeH264();

    /**
     * Saves the codec
     * @param value: string codec
     */
    function change(value: string) {
        codec = value === 'h264' ? 'h264' : 'jpeg';
        if (codec === 'h264' && !h264Supported) {
            // Picked again after a decode failure: give it another try
            clearH264DecodeFailed();
            h264Supported = canDecodeH264();
        }
        saveStreamCodec(codec);
        onChange?.(codec);
    }
</script>

<label class="scs">
    <span class="scs-title">{$t('stream_codec.label')}</span>
    <select class="mp-select scs-select" value={codec} disabled={switching} on:change={(e) => change(e.currentTarget.value)}>
        <option value="jpeg">{$t('stream_codec.jpeg')}</option>
        <option value="h264">{$t('stream_codec.h264')}</option>
    </select>
    {#if h264Supported === false}
        <span class="scs-note warn">{$t('stream_codec.h264_unsupported')}</span>
    {:else if switching}
        <span class="scs-note">{$t('stream_codec.switching')}</span>
    {:else}
        <span class="scs-note">{$t('stream_codec.hint')} {onChange ? $t('stream_codec.live_switch') : $t('stream_codec.viewer_decides')}{#if showNextSessionNote} {$t('stream_codec.next_session')}{/if}</span>
    {/if}
</label>

<style>
    .scs { display: flex; flex-direction: column; gap: 6px; font-size: 12px; color: #cbd5e1; }
    .scs-title { font-weight: 600; }
    .scs-select { width: 100%; }
    .scs-note { font-size: 11px; line-height: 1.4; color: #94a3b8; }
    .scs-note.warn { color: #fbbf24; }
</style>
