<script lang="ts">
    import { t } from 'svelte-i18n';
    import type { EntrySyncResult, SaveResolution } from '#lib/types.ts';
    import { bindingText } from '#lib/saveTexts.ts';

    /**
     * Save entries that changed here and in the cloud: per entry keep the local state, take the cloud's, or start
     * without syncing, the conflict stays open. Used at the game start, `SaveConflictHost` and on the game page
     */
    let {
        title,
        conflicts,
        remote = false,
        confirmLabel,
        allowSkip = true,
        onDecide,
        onCancel
    }: {
        title: string;
        conflicts: EntrySyncResult[];
        /**
         * Asked on behalf of a Remote Play host
         */
        remote?: boolean;
        confirmLabel: string;
        allowSkip?: boolean;
        onDecide: (decisions: Record<string, SaveResolution>) => void;
        onCancel: () => void;
    } = $props();

    let choices = $state<Record<string, SaveResolution>>({});
    const complete = $derived(conflicts.every((c) => choices[c.entry.name]));

    /**
     * Device and date of the remote version
     * @param result: EntrySyncResult sync result
     * @return string Text
     */
    function remoteInfo(result: EntrySyncResult): string {
        if (result.status.status !== 'conflict') return '';
        const device = result.status.remoteDeviceName || $t('saves.unknown_device');
        const date = result.status.remoteModified
            ? new Date(result.status.remoteModified).toLocaleString()
            : $t('common.unknown');
        return $t('saves.conflict_cloud_from', { values: { device, date } });
    }

    /**
     * Closes on Escape
     * @param e: KeyboardEvent event
     */
    function onKeydown(e: KeyboardEvent) {
        if (e.key === 'Escape') onCancel();
    }

    const options: { value: SaveResolution; label: string; sub: string }[] = $derived([
        { value: 'local', label: $t('saves.keep_local'), sub: $t('saves.keep_local_sub') },
        { value: 'cloud', label: $t('saves.take_cloud'), sub: $t('saves.take_cloud_sub') },
        ...(allowSkip ? [{ value: 'skip' as SaveResolution, label: $t('saves.skip'), sub: $t('saves.skip_sub') }] : [])
    ]);
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="sc-backdrop" onclick={onCancel}>
    <div
            class="sc-box"
            onclick={(e) => e.stopPropagation()}
            onkeydown={onKeydown}
            role="dialog"
            tabindex="-1"
            aria-modal="true"
            aria-label={$t('saves.conflict_title')}
    >
        <h2>{$t('saves.conflict_title')}</h2>
        <p class="sc-text">{$t('saves.conflict_desc', { values: { game: title } })}</p>
        {#if remote}
            <p class="sc-hint">{$t('saves.conflict_remote_hint')}</p>
        {/if}

        <div class="sc-list">
            {#each conflicts as conflict (conflict.entry.name)}
                <div class="sc-entry">
                    <div class="sc-entry-head">
                        <span class="sc-name">{conflict.entry.name}</span>
                        <span class="sc-binding">{bindingText($t, conflict.entry)}</span>
                    </div>
                    <div class="sc-meta">{remoteInfo(conflict)}</div>
                    <div class="sc-options" role="radiogroup" aria-label={conflict.entry.name}>
                        {#each options as option (option.value)}
                            <button
                                    type="button"
                                    class="sc-option"
                                    class:selected={choices[conflict.entry.name] === option.value}
                                    role="radio"
                                    aria-checked={choices[conflict.entry.name] === option.value}
                                    onclick={() => (choices = { ...choices, [conflict.entry.name]: option.value })}
                            >
                                <span>{option.label}</span>
                                <small>{option.sub}</small>
                            </button>
                        {/each}
                    </div>
                </div>
            {/each}
        </div>

        <div class="sc-actions">
            <button type="button" class="sc-btn" onclick={onCancel}>{$t('common.cancel')}</button>
            <button type="button" class="sc-btn sc-btn-primary" disabled={!complete} onclick={() => onDecide(choices)}>
                {confirmLabel}
            </button>
        </div>
    </div>
</div>

<style>
    .sc-backdrop {
        position: fixed;
        inset: 0;
        z-index: 10000;
        background: rgba(0, 0, 0, 0.65);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
    }

    .sc-box {
        width: 560px;
        max-width: 100%;
        max-height: 90vh;
        overflow-y: auto;
        background: #1b1f27;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 8px;
        box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
        padding: 22px 24px;
        outline: none;
        box-sizing: border-box;
    }

    h2 {
        margin: 0 0 8px;
        color: #ffffff;
        font-size: 1.15rem;
        font-weight: 600;
    }

    .sc-text {
        margin: 0 0 12px;
        color: #acb2b8;
        font-size: 0.9rem;
        line-height: 1.5;
    }

    .sc-hint {
        margin: 0 0 12px;
        color: #66c0f4;
        font-size: 0.82rem;
    }

    .sc-list {
        display: flex;
        flex-direction: column;
        gap: 12px;
    }

    .sc-entry {
        padding: 12px 14px;
        background: rgba(255, 255, 255, 0.03);
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 6px;
    }

    .sc-entry-head {
        display: flex;
        flex-wrap: wrap;
        align-items: baseline;
        gap: 8px;
    }

    .sc-name {
        color: #ffffff;
        font-weight: 600;
        font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
    }

    .sc-binding,
    .sc-meta {
        color: #8f98a0;
        font-size: 0.8rem;
    }

    .sc-meta {
        margin-top: 4px;
    }

    .sc-options {
        display: flex;
        flex-wrap: wrap;
        gap: 8px;
        margin-top: 10px;
    }

    .sc-option {
        flex: 1 1 140px;
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        gap: 2px;
        margin: 0;
        padding: 8px 10px;
        background: rgba(255, 255, 255, 0.06);
        border: 1px solid transparent;
        border-radius: 4px;
        color: #dfe3e6;
        font-size: 0.86rem;
        text-align: left;
        cursor: pointer;
    }

    .sc-option small {
        color: #8f98a0;
        font-size: 0.75rem;
    }

    .sc-option:hover {
        background: rgba(255, 255, 255, 0.1);
    }

    .sc-option.selected {
        border-color: #66c0f4;
        background: rgba(102, 192, 244, 0.12);
    }

    .sc-actions {
        display: flex;
        justify-content: flex-end;
        gap: 8px;
        margin-top: 20px;
    }

    .sc-btn {
        margin: 0;
        padding: 8px 16px;
        background: rgba(255, 255, 255, 0.08);
        border: none;
        border-radius: 4px;
        color: #dfe3e6;
        font-size: 0.88rem;
        cursor: pointer;
    }

    .sc-btn:hover:not(:disabled) {
        background: rgba(255, 255, 255, 0.14);
    }

    .sc-btn-primary {
        background: #66c0f4;
        color: #0e141b;
        font-weight: 600;
    }

    .sc-btn-primary:hover:not(:disabled) {
        background: #8dd0f7;
    }

    .sc-btn:disabled {
        opacity: 0.45;
        cursor: default;
    }
</style>
