<script lang="ts">
    import { t } from 'svelte-i18n';
    import type { VersionMismatch } from '#lib/versionCheck.ts';

    /**
     * Warning at start: the overall version of the client differs from the one of the backend
     */
    let {
        mismatch,
        backendVersion,
        onClose
    }: {
        mismatch: VersionMismatch;
        /**
         * Overall version of the backend, e.g. "0.8"
         */
        backendVersion: string;
        onClose: () => void;
    } = $props();

    /**
     * Closes on Escape
     * @param e: KeyboardEvent event
     */
    function onKeydown(e: KeyboardEvent) {
        if (e.key === 'Escape') onClose();
    }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="vm-backdrop" onclick={onClose}>
    <div
            class="vm-box"
            onclick={(e) => e.stopPropagation()}
            onkeydown={onKeydown}
            role="alertdialog"
            tabindex="-1"
            aria-modal="true"
            aria-label={$t('version_check.title')}
    >
        <h2>{$t('version_check.title')}</h2>
        <p class="vm-text">
            {$t(mismatch === 'outdated' ? 'version_check.outdated' : 'version_check.newer', { values: { version: backendVersion } })}
        </p>
        <div class="vm-actions">
            <button type="button" class="vm-btn" onclick={onClose}>{$t('common.close')}</button>
        </div>
    </div>
</div>

<style>
    .vm-backdrop {
        position: fixed;
        inset: 0;
        z-index: 10001;
        background: rgba(0, 0, 0, 0.65);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
    }

    .vm-box {
        width: 420px;
        max-width: 100%;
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
        font-size: 1.1rem;
        font-weight: 600;
    }

    .vm-text {
        margin: 0;
        color: #acb2b8;
        font-size: 0.9rem;
        line-height: 1.5;
    }

    .vm-actions {
        display: flex;
        justify-content: flex-end;
        margin-top: 20px;
    }

    .vm-btn {
        margin: 0;
        padding: 8px 16px;
        background: #66c0f4;
        border: none;
        border-radius: 4px;
        color: #0e141b;
        font-size: 0.88rem;
        font-weight: 600;
        cursor: pointer;
    }

    .vm-btn:hover {
        background: #8dd0f7;
    }
</style>
