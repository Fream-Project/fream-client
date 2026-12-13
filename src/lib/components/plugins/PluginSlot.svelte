<script lang="ts">
    /**
     * Every running plugin that has a page for this slot, e.g a panel on the game page
     */
    import { activePlugins, type PluginSlotName } from '#lib/plugins/clientPlugins.ts';
    import PluginFrame from './PluginFrame.svelte';

    let { name, context = {} }: { name: PluginSlotName; context?: Record<string, unknown> } = $props();

    const plugins = $derived($activePlugins.filter((p) => p.client.pages[name]));
</script>

{#each plugins as plugin (plugin.id + plugin.versionKey)}
    <div class="plugin-slot" data-plugin={plugin.id}>
        <PluginFrame {plugin} area={name} {context} autoHeight />
    </div>
{/each}

<style>
    .plugin-slot {
        margin-top: 16px;
    }
</style>
