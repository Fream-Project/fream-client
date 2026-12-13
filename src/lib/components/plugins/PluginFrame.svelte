<script lang="ts">
    /**
     * One page of a plugin in a sandboxed iframe, no access to the client, talks only through the bridge
     */
    import { onDestroy } from 'svelte';
    import { registerFrame } from '#lib/plugins/bridge.ts';
    import { pluginFileUrl, type ActivePlugin, type PluginSlotName } from '#lib/plugins/clientPlugins.ts';

    let {
        plugin,
        area,
        context = {},
        autoHeight = false,
        title = ''
    }: {
        plugin: ActivePlugin;
        area: PluginSlotName;
        context?: Record<string, unknown>;
        /**
         * Height follows the page, the SDK reports it, otherwise the frame fills its parent
         */
        autoHeight?: boolean;
        title?: string;
    } = $props();

    let frame: HTMLIFrameElement | undefined = $state();
    let height = $state(0);
    let unregister: (() => void) | null = null;

    const src = $derived(plugin.client.pages[area] ? pluginFileUrl(plugin.base, plugin.client.pages[area]!) : '');

    $effect(() => {
        const win = frame?.contentWindow;
        if (!win) return;
        unregister?.();
        unregister = registerFrame(win, { plugin, slot: area, context, onResize: (h) => (height = h) });
        return () => {
            unregister?.();
            unregister = null;
        };
    });

    onDestroy(() => unregister?.());
</script>

{#if src}
    <iframe
            bind:this={frame}
            class="plugin-frame"
            class:auto={autoHeight}
            style={autoHeight ? `height: ${Math.max(height, 40)}px` : ''}
            {src}
            title={title || plugin.name}
            sandbox="allow-scripts allow-forms allow-popups allow-modals allow-downloads"
            referrerpolicy="no-referrer"
    ></iframe>
{/if}

<style>
    .plugin-frame {
        display: block;
        width: 100%;
        height: 100%;
        border: 0;
        background: transparent;
    }
    .plugin-frame.auto {
        height: auto;
    }
</style>
