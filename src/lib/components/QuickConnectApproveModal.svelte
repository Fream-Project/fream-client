<script lang="ts">
    import { t } from 'svelte-i18n';
    import { onMount } from 'svelte';
    import { quickConnectLookup, quickConnectApprove, type QuickConnectCheck } from '#lib/api.ts';

    /**
     * Logged-in client: enter the code another client shows on its login screen, check which device it is and
     * log it in as the current user
     */
    let { onClose }: { onClose: () => void } = $props();

    const CODE_LENGTH = 6;

    let step = $state<'enter' | 'confirm' | 'done'>('enter');
    let code = $state('');
    let deviceName = $state('');
    let error = $state<string | null>(null);
    let busy = $state(false);
    let codeInput: HTMLInputElement | undefined = $state();

    const cleanCode = $derived(code.toUpperCase().replace(/[^A-Z0-9]/g, ''));

    onMount(() => codeInput?.focus());

    /**
     * Shows the code as "ABC DEF" while typing
     */
    function onCodeInput() {
        const c = code.toUpperCase().replace(/[^A-Z0-9]/g, '').slice(0, CODE_LENGTH);
        code = c.length > 3 ? `${c.slice(0, 3)} ${c.slice(3)}` : c;
        error = null;
    }

    /**
     * Text of a failed check
     * @param check: QuickConnectCheck result
     * @return string Text
     */
    function errorText(check: QuickConnectCheck): string {
        if (check.ok) return '';
        if (check.error === 'INVALID_CODE') return $t('quick_connect.error_invalid');
        if (check.error === 'RATE_LIMITED') return $t('quick_connect.error_rate_limited');
        return $t('error.generic');
    }

    /**
     * Looks up the code
     */
    async function lookup() {
        if (cleanCode.length !== CODE_LENGTH || busy) return;
        busy = true;
        try {
            const res = await quickConnectLookup(cleanCode);
            if (res.ok) {
                deviceName = res.deviceName;
                step = 'confirm';
            } else {
                error = errorText(res);
            }
        } catch {
            error = $t('error.generic');
        } finally {
            busy = false;
        }
    }

    /**
     * Approves the device
     */
    async function approve() {
        if (busy) return;
        busy = true;
        try {
            const res = await quickConnectApprove(cleanCode);
            if (res.ok) {
                deviceName = res.deviceName || deviceName;
                step = 'done';
            } else {
                // Expired meanwhile, 30 s: back to entering the new code
                error = errorText(res);
                step = 'enter';
                code = '';
            }
        } catch {
            error = $t('error.generic');
        } finally {
            busy = false;
        }
    }

    /**
     * Closes on Escape
     * @param e: KeyboardEvent event
     */
    function onKeydown(e: KeyboardEvent) {
        if (e.key === 'Escape') onClose();
        if (e.key === 'Enter') {
            if (step === 'enter') void lookup();
            else if (step === 'confirm') void approve();
            else onClose();
        }
    }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="qa-backdrop" onclick={onClose}>
    <div
            class="qa-box"
            onclick={(e) => e.stopPropagation()}
            onkeydown={onKeydown}
            role="dialog"
            tabindex="-1"
            aria-modal="true"
            aria-label={$t('quick_connect.approve_title')}
    >
        <h2>{$t('quick_connect.approve_title')}</h2>

        {#if step === 'enter'}
            <p class="qa-text">{$t('quick_connect.approve_hint')}</p>
            <input
                    bind:this={codeInput}
                    class="qa-code-input"
                    type="text"
                    inputmode="text"
                    autocomplete="off"
                    spellcheck="false"
                    maxlength="7"
                    placeholder="ABC DEF"
                    bind:value={code}
                    oninput={onCodeInput}
                    aria-label={$t('quick_connect.code_label')}
            />
            {#if error}<div class="qa-error">{error}</div>{/if}
            <div class="qa-actions">
                <button type="button" class="qa-btn" onclick={onClose}>{$t('common.cancel')}</button>
                <button type="button" class="qa-btn qa-btn-primary" disabled={cleanCode.length !== CODE_LENGTH || busy} onclick={lookup}>
                    {$t('quick_connect.continue')}
                </button>
            </div>
        {:else if step === 'confirm'}
            <p class="qa-text">{$t('quick_connect.confirm_question')}</p>
            <div class="qa-device">
                <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <rect x="3" y="4" width="18" height="12" rx="2"/>
                    <path d="M8 20h8M12 16v4"/>
                </svg>
                <span>{deviceName || $t('quick_connect.unknown_device')}</span>
            </div>
            <p class="qa-warning">{$t('quick_connect.confirm_warning')}</p>
            {#if error}<div class="qa-error">{error}</div>{/if}
            <div class="qa-actions">
                <button type="button" class="qa-btn" onclick={onClose}>{$t('common.cancel')}</button>
                <button type="button" class="qa-btn qa-btn-primary" disabled={busy} onclick={approve}>
                    {$t('quick_connect.approve_button')}
                </button>
            </div>
        {:else}
            <p class="qa-text">{$t('quick_connect.done', { values: { device: deviceName || $t('quick_connect.unknown_device') } })}</p>
            <div class="qa-actions">
                <button type="button" class="qa-btn qa-btn-primary" onclick={onClose}>{$t('common.close')}</button>
            </div>
        {/if}
    </div>
</div>

<style>
    .qa-backdrop {
        position: fixed;
        inset: 0;
        z-index: 10000;
        background: rgba(0, 0, 0, 0.65);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
    }

    .qa-box {
        width: 400px;
        max-width: 100%;
        background: #1b1f27;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 8px;
        box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
        padding: 22px 24px;
        outline: none;
    }

    h2 {
        margin: 0 0 8px;
        color: #ffffff;
        font-size: 1.15rem;
        font-weight: 600;
    }

    .qa-text {
        margin: 0 0 16px;
        color: #acb2b8;
        font-size: 0.9rem;
        line-height: 1.5;
    }

    .qa-code-input {
        width: 100%;
        box-sizing: border-box;
        padding: 12px;
        background: #12151b;
        border: 1px solid rgba(255, 255, 255, 0.12);
        border-radius: 6px;
        color: #ffffff;
        font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
        font-size: 1.8rem;
        font-weight: 700;
        letter-spacing: 0.25em;
        text-align: center;
        text-transform: uppercase;
        outline: none;
    }

    .qa-code-input:focus {
        border-color: #66c0f4;
    }

    .qa-device {
        display: flex;
        align-items: center;
        gap: 12px;
        padding: 12px 14px;
        background: rgba(102, 192, 244, 0.08);
        border: 1px solid rgba(102, 192, 244, 0.3);
        border-radius: 6px;
        color: #ffffff;
        font-weight: 600;
    }

    .qa-device svg {
        color: #66c0f4;
        flex-shrink: 0;
    }

    .qa-warning {
        margin: 12px 0 0;
        color: #8f98a0;
        font-size: 0.8rem;
        line-height: 1.5;
    }

    .qa-error {
        margin-top: 10px;
        color: #ff7b7b;
        font-size: 0.85rem;
    }

    .qa-actions {
        display: flex;
        justify-content: flex-end;
        gap: 8px;
        margin-top: 20px;
    }

    .qa-btn {
        margin: 0;
        padding: 8px 16px;
        background: rgba(255, 255, 255, 0.08);
        border: none;
        border-radius: 4px;
        color: #dfe3e6;
        font-size: 0.88rem;
        cursor: pointer;
    }

    .qa-btn:hover:not(:disabled) {
        background: rgba(255, 255, 255, 0.14);
    }

    .qa-btn-primary {
        background: #66c0f4;
        color: #0e141b;
        font-weight: 600;
    }

    .qa-btn-primary:hover:not(:disabled) {
        background: #8dd0f7;
    }

    .qa-btn:disabled {
        opacity: 0.45;
        cursor: default;
    }
</style>
