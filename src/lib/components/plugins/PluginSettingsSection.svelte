<script lang="ts">
    /**
     * Settings: the client plugins of this server, switch on / off, their settings pages
     */
    import { t } from '#lib/i18n-helper.ts';
    import { locale } from 'svelte-i18n';
    import {
        activePlugins, answerConsent, consents, offeredPlugins, pluginProblems, pluginTitle, type ServerPlugin
    } from '#lib/plugins/clientPlugins.ts';
    import PluginFrame from './PluginFrame.svelte';
    import { clearSkipped, isSkipped, runsScript, safeMode } from '#lib/plugins/uiPlugins.ts';

    /**
     * A ui plugin skipped after it broke the start: the user tries it again, reload
     * @param id: string
     */
    function tryAgain(id: string) {
        clearSkipped(id);
        location.reload();
    }

    let busy = $state<string | null>(null);
    let error = $state('');

    /**
     * Turns a plugin on or off
     * @param p: ServerPlugin plugin
     * @param on: boolean on
     */
    async function setEnabled(p: ServerPlugin, on: boolean) {
        busy = p.id;
        error = '';
        try {
            await answerConsent(p, on);
        } catch (e) {
            error = e instanceof Error ? e.message : String(e);
        }
        busy = null;
    }

    /**
     * Plugin runs
     * @param id: string plugin id
     * @return true if active
     */
    const running = (id: string) => $activePlugins.find((a) => a.id === id);
</script>

<section class="info-section settings-section">
    <h2>{$t('plugins.settings_title')}</h2>
    {#if $safeMode}
        <p class="ps-error">{$t('plugins.safe_mode')}</p>
    {/if}
    {#if $offeredPlugins.length === 0}
        <p class="ps-empty">{$t('plugins.none')}</p>
    {/if}
    {#if error}<p class="ps-error">{error}</p>{/if}
    {#each $offeredPlugins as p (p.id)}
        {@const active = running(p.id)}
        {@const answer = $consents[p.id]}
        <div class="ps-plugin">
            <div class="ps-head">
                <div>
                    <div class="ps-name">{pluginTitle(p, $locale)} <span class="ps-version">{p.version}</span></div>
                    <div class="ps-meta">
                        {$t(`plugins.level.${p.client?.level ?? 'sandbox'}`)}
                        {#if p.clientRequired} - {$t('plugins.required')}{/if}
                        {#if $pluginProblems[p.id]} - <span class="ps-error">{$pluginProblems[p.id]}</span>{/if}
                        {#if !answer || answer.versionKey !== p.versionKey} - {$t('plugins.not_answered')}{/if}
                    </div>
                </div>
                {#if !p.clientRequired || p.client?.level === 'native'}
                    <label class="ps-toggle">
                        <input type="checkbox" checked={!!active} disabled={busy === p.id || !!$pluginProblems[p.id]}
                               onchange={(e) => setEnabled(p, (e.currentTarget as HTMLInputElement).checked)} />
                        {$t('plugins.enabled')}
                    </label>
                {:else if !active}
                    <button class="btn-action" disabled={busy === p.id} onclick={() => setEnabled(p, true)}>{$t('plugins.consent.accept')}</button>
                {/if}
            </div>
            {#if active && runsScript(active.client.level) && isSkipped(active)}
                <p class="ps-meta">
                    {$t('plugins.skipped')}
                    <button class="btn-action" onclick={() => tryAgain(p.id)}>{$t('plugins.try_again')}</button>
                </p>
            {/if}
            {#if active?.client.pages.settings}
                <div class="ps-frame"><PluginFrame plugin={active} area="settings" autoHeight /></div>
            {/if}
        </div>
    {/each}
</section>

<style>
    .ps-empty { color: #8f98a0; }
    .ps-error { color: #e5534b; }
    .ps-plugin {
        border-top: 1px solid rgba(255, 255, 255, 0.05);
        padding: 12px 0;
    }
    .ps-head {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: 12px;
    }
    .ps-name { color: #fff; font-weight: 600; }
    .ps-version { color: #8f98a0; font-weight: 400; font-size: 0.85rem; margin-left: 6px; }
    .ps-meta { color: #8f98a0; font-size: 0.8rem; margin-top: 2px; }
    .ps-toggle { display: flex; align-items: center; gap: 6px; cursor: pointer; }
    .ps-frame { margin-top: 10px; }
</style>
