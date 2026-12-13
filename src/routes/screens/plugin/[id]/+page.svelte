<script lang="ts">
    /**
     * A plugin's own page, main window, or its overlay window, ?slot=overlay
     */
    import { page } from '$app/state';
    import { onMount } from 'svelte';
    import { locale } from 'svelte-i18n';
    import { t } from '#lib/i18n-helper.ts';
    import { activePlugins, loadClientPlugins, pluginTitle, type PluginSlotName } from '#lib/plugins/clientPlugins.ts';
    import PluginFrame from '#lib/components/plugins/PluginFrame.svelte';

    const id = $derived(page.params.id);
    const slot = $derived((page.url.searchParams.get('slot') === 'overlay' ? 'overlay' : 'page') as PluginSlotName);
    const plugin = $derived($activePlugins.find((p) => p.id === id && p.client.pages[slot]));
    let loaded = $state(false);

    onMount(async () => {
        // In an overlay window the plugin list is not loaded yet
        if ($activePlugins.length === 0) await loadClientPlugins({ passive: window.self !== window.top }).catch(() => {});
        loaded = true;
    });
</script>

<div class="plugin-page" class:overlay={slot === 'overlay'}>
    {#if plugin}
        {#if slot === 'page'}<h2 class="plugin-page-title">{pluginTitle(plugin, $locale)}</h2>{/if}
        <div class="plugin-page-body">
            <PluginFrame {plugin} area={slot} title={pluginTitle(plugin, $locale)} />
        </div>
    {:else if loaded}
        <p class="plugin-page-missing">{$t('plugins.not_available')}</p>
    {/if}
</div>

<style>
    .plugin-page {
        display: flex;
        flex-direction: column;
        height: calc(100vh - 140px);
        padding: 20px;
        box-sizing: border-box;
    }
    .plugin-page.overlay {
        height: 100vh;
        padding: 0;
    }
    .plugin-page-title {
        margin: 0 0 12px;
        color: #fff;
    }
    .plugin-page-body {
        flex: 1;
        min-height: 0;
    }
    .plugin-page-missing {
        color: #8f98a0;
    }
</style>
