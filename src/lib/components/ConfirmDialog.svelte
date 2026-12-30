<script lang="ts">
    import { t } from 'svelte-i18n';

    /**
     * A question with "cancel" and one action, or with `notice` a notice with one button, reachable with the
     * controller (replaces `confirm()` and `alert()`), shown centrally by `DialogHost`, see `dialogs.ts`
     */
    let {
        title,
        message,
        confirmLabel,
        danger = false,
        checkboxLabel = null,
        notice = false,
        onConfirm,
        onCancel
    }: {
        title: string;
        message: string;
        confirmLabel: string;
        danger?: boolean;
        /**
         * An option shown with the question, e.g. "also delete ", its value is passed to `onConfirm`.
         */
        checkboxLabel?: string | null;
        /**
         * Only one button, `confirmLabel`, for notices such as errors
         */
        notice?: boolean;
        onConfirm: (checked: boolean) => void;
        onCancel: () => void;
    } = $props();

    let checked = $state(false);

    /**
     * Confirms on Enter, cancels on Escape
     * @param e: KeyboardEvent event
     */
    function onKeydown(e: KeyboardEvent) {
        if (e.key === 'Escape') onCancel();
    }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="cd-backdrop" onclick={onCancel}>
    <div
            class="cd-box"
            onclick={(e) => e.stopPropagation()}
            onkeydown={onKeydown}
            role="dialog"
            tabindex="-1"
            aria-modal="true"
            aria-label={title}
    >
        <h2>{title}</h2>
        <p class="cd-text">{message}</p>
        {#if checkboxLabel}
            <label class="cd-check">
                <input type="checkbox" bind:checked />
                <span>{checkboxLabel}</span>
            </label>
        {/if}
        <div class="cd-actions">
            {#if !notice}
                <button type="button" class="cd-btn" onclick={onCancel}>{$t('common.cancel')}</button>
            {/if}
            <button type="button" class="cd-btn" class:cd-danger={danger} class:cd-primary={!danger} onclick={() => onConfirm(checked)}>
                {confirmLabel}
            </button>
        </div>
    </div>
</div>

<style>
    .cd-backdrop {
        position: fixed;
        inset: 0;
        z-index: 10001;
        background: rgba(0, 0, 0, 0.65);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
    }

    .cd-box {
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

    .cd-text {
        margin: 0;
        color: #acb2b8;
        font-size: 0.9rem;
        line-height: 1.5;
        white-space: pre-line;
    }

    .cd-check {
        display: flex;
        align-items: flex-start;
        gap: 8px;
        margin-top: 14px;
        color: #dfe3e6;
        font-size: 0.86rem;
        cursor: pointer;
    }

    .cd-actions {
        display: flex;
        justify-content: flex-end;
        gap: 8px;
        margin-top: 20px;
    }

    .cd-btn {
        margin: 0;
        padding: 8px 16px;
        background: rgba(255, 255, 255, 0.08);
        border: none;
        border-radius: 4px;
        color: #dfe3e6;
        font-size: 0.88rem;
        cursor: pointer;
    }

    .cd-btn:hover {
        background: rgba(255, 255, 255, 0.14);
    }

    .cd-primary {
        background: #66c0f4;
        color: #0e141b;
        font-weight: 600;
    }

    .cd-primary:hover {
        background: #8dd0f7;
    }

    .cd-danger {
        background: #c94a4a;
        color: #ffffff;
        font-weight: 600;
    }

    .cd-danger:hover {
        background: #dd5c5c;
    }
</style>
