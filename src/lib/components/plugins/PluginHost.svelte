<script lang="ts">
    /**
     * Mounted once in the main window: hidden background pages of the running plugins, they receive server messages and can show toasts and the stylesheets of theme plugins
     */
    import { activePlugins, pluginFileUrl } from '#lib/plugins/clientPlugins.ts';
    import { syncUiPlugins } from '#lib/plugins/uiPlugins.ts';
    import PluginFrame from './PluginFrame.svelte';

    let { background = true, windowKind = 'main' }: { background?: boolean; windowKind?: string } = $props();

    // ui plugins run in every window of the client, they learn which one from fream.info.window
    $effect(() => {
        void syncUiPlugins($activePlugins, windowKind);
    });

    const themes = $derived(
        $activePlugins.filter((p) => p.client.theme && ['theme', 'ui', 'native'].includes(p.client.level))
    );
    const backgrounds = $derived($activePlugins.filter((p) => p.client.pages.background));
</script>

<svelte:head>
    {#each themes as p (p.id + p.versionKey)}
        <link rel="stylesheet" href={pluginFileUrl(p.base, p.client.theme!)} data-plugin-theme={p.id} />
    {/each}
</svelte:head>

{#if background}
    <div class="plugin-backgrounds" aria-hidden="true">
        {#each backgrounds as plugin (plugin.id + plugin.versionKey)}
            <PluginFrame {plugin} area="background" />
        {/each}
    </div>
{/if}

<style>
    .plugin-backgrounds {
        position: fixed;
        width: 0;
        height: 0;
        overflow: hidden;
        pointer-events: none;
    }
</style>
