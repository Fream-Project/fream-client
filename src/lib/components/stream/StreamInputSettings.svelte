<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { t } from 'svelte-i18n';
    import { streamInputPrefs, saveStreamInputPrefs } from '#lib/stream/inputPrefs.ts';
    import { padConfig, savePadConfig, nativePadsSnapshot, type NativePadSnapshot } from '#lib/stream/padConfig.ts';

    /**
     * Shown in the stream viewer menu and on the settings page, both edit the same preferences
     */
    let pads: NativePadSnapshot[] = [];
    let pollTimer: ReturnType<typeof setInterval> | null = null;

    /**
     * Reloads the pads
     */
    async function refresh() {
        pads = await nativePadsSnapshot();
    }

    /**
     * Turns a pad on or off
     * @param id: string pad id
     * @param enabled: boolean on
     */
    function toggleController(id: string, enabled: boolean) {
        const rest = $padConfig.disabled.filter((d) => d !== id);
        savePadConfig({ ...$padConfig, disabled: enabled ? rest : [...rest, id] });
    }

    onMount(() => {
        void refresh();
        pollTimer = setInterval(refresh, 500);
    });

    onDestroy(() => {
        if (pollTimer) clearInterval(pollTimer);
    });
</script>

<div class="sis">
    <div class="sis-group-title">{$t('stream_input.controllers')}</div>
    {#if pads.length === 0}
        <p class="sis-empty">{$t('stream_input.no_controllers')}</p>
    {:else}
        {#each pads as p (p.id)}
            <label class="sis-row">
                <input type="checkbox" checked={p.enabled} on:change={(e) => toggleController(p.id, e.currentTarget.checked)} />
                <span class="sis-label" title={p.id}>{p.name}</span>
                {#if !p.enabled}
                    <span class="sis-badge off">{$t('stream_input.off')}</span>
                {:else if p.player !== null}
                    <span class="sis-badge">{$t('stream_input.player', { values: { n: p.player + 1 } })}</span>
                {:else}
                    <span class="sis-badge wait">{$t('stream_input.waiting')}</span>
                {/if}
            </label>
        {/each}
    {/if}

    <div class="sis-group-title">{$t('stream_input.keyboard_mouse')}</div>
    <label class="sis-row">
        <input
                type="checkbox"
                checked={$streamInputPrefs.keyboard}
                on:change={(e) => saveStreamInputPrefs({ ...$streamInputPrefs, keyboard: e.currentTarget.checked })}
        />
        <span class="sis-label">{$t('stream_input.keyboard')}</span>
    </label>
    <label class="sis-row">
        <input
                type="checkbox"
                checked={$streamInputPrefs.mouse}
                on:change={(e) => saveStreamInputPrefs({ ...$streamInputPrefs, mouse: e.currentTarget.checked })}
        />
        <span class="sis-label">{$t('stream_input.mouse')}</span>
    </label>
    <label class="sis-row" title={$t('stream_input.capture_mouse_hint')}>
        <input
                type="checkbox"
                checked={$streamInputPrefs.captureMouse}
                disabled={!$streamInputPrefs.mouse}
                on:change={(e) => saveStreamInputPrefs({ ...$streamInputPrefs, captureMouse: e.currentTarget.checked })}
        />
        <span class="sis-label">{$t('stream_input.capture_mouse')}</span>
    </label>
    <p class="sis-hint">{$t('stream_input.hint')}</p>
</div>

<style>
    .sis {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .sis-group-title {
        margin-top: 4px;
        font-size: 11px;
        font-weight: 600;
        color: #94a3b8;
    }
    .sis-row {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 6px 8px;
        border-radius: 6px;
        background: rgba(30, 41, 59, 0.45);
        font-size: 13px;
        color: #e2e8f0;
        cursor: pointer;
    }
    .sis-row input {
        width: 18px;
        height: 18px;
        flex-shrink: 0;
        accent-color: #10b981;
    }
    .sis-label {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .sis-badge {
        flex-shrink: 0;
        padding: 1px 7px;
        border-radius: 999px;
        font-size: 10px;
        font-weight: 700;
        color: #6ee7b7;
        background: rgba(16, 185, 129, 0.15);
    }
    .sis-badge.wait { color: #fbbf24; background: rgba(251, 191, 36, 0.12); }
    .sis-badge.off { color: #94a3b8; background: rgba(148, 163, 184, 0.12); }
    .sis-empty,
    .sis-hint {
        margin: 0;
        font-size: 11px;
        line-height: 1.4;
        color: #94a3b8;
    }
</style>
