<script lang="ts">
    /**
     * A named area of a core page where ui plugins can add their own content, fream.areas.add
     */
    import { areaMounts, type MountFn } from '#lib/plugins/uiPlugins.ts';

    let { name, context = {} }: { name: string; context?: Record<string, unknown> } = $props();

    const entries = $derived($areaMounts[name] ?? []);

    /**
     * Svelte action: runs the plugin's mount function on its own element and its cleanup when it goes
     * @param node: HTMLElement
     * @param params: object
     */
    function mountPlugin(node: HTMLElement, params: { mount: MountFn; pluginId: string; context: Record<string, unknown> }) {
        let cleanup: void | (() => void);
        const run = (p: typeof params) => {
            try {
                cleanup = p.mount(node, p.context);
            } catch (e) {
                console.error(`[Plugins] ${p.pluginId}: area ${name} failed`, e);
            }
        };
        run(params);
        return {
            update(next: typeof params) {
                if (typeof cleanup === 'function') cleanup();
                node.replaceChildren();
                run(next);
            },
            destroy() {
                if (typeof cleanup === 'function') cleanup();
            }
        };
    }
</script>

{#each entries as entry (entry)}
    <div class="plugin-area" data-area={name} data-plugin={entry.pluginId}
         use:mountPlugin={{ mount: entry.mount, pluginId: entry.pluginId, context }}></div>
{/each}
