<script lang="ts">
    /**
     * A core page replaced by a ui plugin, fream.pages.replace
     */
    import { page } from '$app/state';
    import type { MountFn } from '#lib/plugins/uiPlugins.ts';

    let { pluginId, mount }: { pluginId: string; mount: MountFn } = $props();

    let container: HTMLElement | undefined = $state();

    $effect(() => {
        if (!container) return;
        const context = { route: page.route.id, params: { ...page.params }, url: page.url.href };
        let cleanup: void | (() => void);
        try {
            cleanup = mount(container, context);
        } catch (e) {
            console.error(`[Plugins] ${pluginId}: page failed`, e);
        }
        return () => {
            if (typeof cleanup === 'function') cleanup();
            container?.replaceChildren();
        };
    });
</script>

<div class="plugin-page-override" data-plugin={pluginId} bind:this={container}></div>
