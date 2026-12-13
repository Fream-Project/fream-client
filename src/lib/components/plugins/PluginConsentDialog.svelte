<script lang="ts">
    /**
     * Asks the user about the next plugin version waiting for an answer, one at a time
     */
    import { t } from '#lib/i18n-helper.ts';
    import { locale } from 'svelte-i18n';
    import { answerConsent, pendingConsents, pluginTitle, postponeConsent } from '#lib/plugins/clientPlugins.ts';

    const current = $derived($pendingConsents[0] ?? null);
    let busy = $state(false);
    let error = $state('');

    /**
     * Answers the version request
     * @param accepted: boolean accepted
     */
    async function answer(accepted: boolean) {
        if (!current) return;
        busy = true;
        error = '';
        try {
            await answerConsent(current, accepted);
        } catch (e) {
            error = e instanceof Error ? e.message : String(e);
        }
        busy = false;
    }

    const slots = $derived(current?.client ? Object.keys(current.client.pages) : []);
</script>

{#if current && current.client}
    <div class="pc-backdrop">
        <div class="pc-box" role="dialog" aria-modal="true" aria-label={$t('plugins.consent.title')}>
            <h3>{$t('plugins.consent.title')}</h3>
            <p class="pc-name">{pluginTitle(current, $locale)} <span class="pc-version">{current.version}</span></p>
            {#if current.clientRequired && current.client.level !== 'native'}
                <p class="pc-required">{$t('plugins.consent.required')}</p>
            {/if}
            {#if current.client.level === 'native'}
                <p class="pc-required">{$t('plugins.consent.native_warning')}</p>
            {/if}

            <div class="pc-row">
                <span class="pc-label">{$t('plugins.consent.level')}</span>
                <span class="pc-level pc-level-{current.client.level}">{$t(`plugins.level.${current.client.level}`)}</span>
            </div>
            <p class="pc-hint">{$t(`plugins.level_hint.${current.client.level}`)}</p>

            {#if slots.length > 0}
                <div class="pc-row">
                    <span class="pc-label">{$t('plugins.consent.shows')}</span>
                    <span>{slots.map((s) => $t(`plugins.slot.${s}`)).join(', ')}</span>
                </div>
            {/if}

            <div class="pc-row">
                <span class="pc-label">{$t('plugins.consent.network')}</span>
                {#if current.client.network.length === 0}
                    <span>{$t('plugins.consent.network_none')}</span>
                {:else if current.client.network.includes('*')}
                    <span class="pc-warn">{$t('plugins.consent.network_any')}</span>
                {:else}
                    <span class="pc-mono">{current.client.network.join(', ')}</span>
                {/if}
            </div>

            {#if current.permissions.length > 0}
                <div class="pc-row">
                    <span class="pc-label">{$t('plugins.consent.rights')}</span>
                    <span>{current.permissions.map((p) => p.name).join(', ')}</span>
                </div>
            {/if}

            {#if error}<p class="pc-error">{error}</p>{/if}

            <div class="pc-actions">
                {#if current.clientRequired && current.client.level !== 'native'}
                    <button class="pc-btn" disabled={busy} onclick={() => postponeConsent(current!)}>{$t('plugins.consent.later')}</button>
                {:else}
                    <button class="pc-btn" disabled={busy} onclick={() => answer(false)}>{$t('plugins.consent.decline')}</button>
                {/if}
                <button class="pc-btn primary" disabled={busy} onclick={() => answer(true)}>{$t('plugins.consent.accept')}</button>
            </div>
        </div>
    </div>
{/if}

<style>
    .pc-backdrop {
        position: fixed;
        inset: 0;
        z-index: 3000;
        background: rgba(0, 0, 0, 0.6);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
    }
    .pc-box {
        width: 100%;
        max-width: 480px;
        background: #1b2838;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 8px;
        padding: 20px 22px;
        color: #c6d4df;
        box-shadow: 0 20px 50px rgba(0, 0, 0, 0.5);
    }
    h3 {
        margin: 0 0 6px;
        color: #fff;
        font-size: 1.15rem;
    }
    .pc-name {
        margin: 0 0 12px;
        font-weight: 700;
        color: #66c0f4;
    }
    .pc-version {
        color: #8f98a0;
        font-weight: 400;
        font-size: 0.85rem;
        margin-left: 6px;
    }
    .pc-required {
        margin: 0 0 10px;
        font-size: 0.85rem;
        color: #e8b04a;
    }
    .pc-row {
        display: flex;
        gap: 10px;
        margin: 6px 0;
        font-size: 0.9rem;
    }
    .pc-label {
        min-width: 110px;
        color: #8f98a0;
    }
    .pc-hint {
        margin: 0 0 8px 120px;
        font-size: 0.8rem;
        color: #8f98a0;
    }
    .pc-level-sandbox { color: #5ba32b; }
    .pc-level-theme { color: #66c0f4; }
    .pc-level-ui, .pc-level-native, .pc-warn { color: #e5534b; font-weight: 700; }
    .pc-mono {
        font-family: monospace;
        word-break: break-all;
    }
    .pc-error {
        color: #e5534b;
        font-size: 0.85rem;
    }
    .pc-actions {
        display: flex;
        justify-content: flex-end;
        gap: 10px;
        margin-top: 16px;
    }
    .pc-btn {
        padding: 8px 16px;
        border-radius: 4px;
        border: 1px solid rgba(255, 255, 255, 0.12);
        background: transparent;
        color: #c6d4df;
        cursor: pointer;
    }
    .pc-btn.primary {
        background: #66c0f4;
        border-color: #66c0f4;
        color: #10141b;
        font-weight: 700;
    }
    .pc-btn:disabled {
        opacity: 0.5;
        cursor: default;
    }
</style>
