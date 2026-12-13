<script lang="ts">
    import { onMount, onDestroy } from 'svelte';
    import { t } from 'svelte-i18n';
    import { invoke } from '@tauri-apps/api/core';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import { browserHome } from '#lib/overlaySettings.ts';

    /**
     * Web browser of the in-game overlay, every tab is a native webview of the overlay process
     * websites refuse iframes, placed over the content area, only the active tab is shown
     * `visible`: the browser window is shown and not covered by another overlay window. `layoutVersion` changes
     * whenever windows move / resize, so the webview follows
     */
    let {
        visible,
        layoutVersion,
        clipBottom = Infinity,
        edge = 0
    }: {
        visible: boolean;
        layoutVersion: number;
        /**
         * The webview is native and lies above everything: it must end above this y, the overlay's bar
         */
        clipBottom?: number;
        /**
         * Kept free at the right / bottom so the window's resize handles stay reachable
         */
        edge?: number;
    } = $props();

    /**
     * Browser tab
     */
    interface Tab {
        id: string;
        url: string;
        title: string;
        loading: boolean;
    }

    let tabs = $state<Tab[]>([]);
    let activeId = $state<string | null>(null);
    let address = $state('');
    let content: HTMLDivElement | undefined = $state();
    let unlisten: UnlistenFn[] = [];
    let tabCounter = 0;

    const active = $derived(tabs.find((tab) => tab.id === activeId) ?? null);

    /**
     * Place of the page area
     * @return Position and size
     */
    function rect() {
        const r = content?.getBoundingClientRect();
        if (!r) return { x: 0, y: 0, width: 1, height: 1 };
        const bottom = Math.min(r.bottom - edge, clipBottom);
        return { x: r.left, y: r.top, width: Math.max(1, r.width - edge), height: Math.max(1, bottom - r.top) };
    }

    /**
     * Text from the address bar -> URL: an address as is (https:// added), anything else a search
     * @param input: string
     * @return string
     */
    export function toUrl(input: string): string {
        const text = input.trim();
        if (!text) return browserHome();
        if (/^https?:\/\//i.test(text)) return text;
        if (!/\s/.test(text) && /^[^/]+\.[a-z]{2,}(?::\d+)?(\/.*)?$/i.test(text)) return `https://${text}`;
        return `https://duckduckgo.com/?q=${encodeURIComponent(text)}`;
    }

    /**
     * Opens a tab
     * @param url: string URL
     */
    async function openTab(url = browserHome()) {
        const id = `t${Date.now().toString(36)}${tabCounter++}`;
        tabs = [...tabs, { id, url, title: '', loading: true }];
        // Hide the previous tab first: only one webview is visible
        if (activeId) await setBounds(activeId, false);
        activeId = id;
        address = url;
        const r = rect();
        try {
            await invoke('overlay_browser_open', { tab: id, url, ...r });
            await syncBounds();
        } catch (e) {
            console.error('[Overlay] browser tab failed:', e);
        }
    }

    /**
     * Closes a tab
     * @param id: string tab id
     */
    async function closeTab(id: string) {
        await invoke('overlay_browser_close', { tab: id }).catch(() => {});
        const index = tabs.findIndex((tab) => tab.id === id);
        tabs = tabs.filter((tab) => tab.id !== id);
        if (activeId === id) {
            const next = tabs[Math.min(index, tabs.length - 1)] ?? null;
            activeId = next?.id ?? null;
            address = next?.url ?? '';
            await syncBounds();
        }
        if (tabs.length === 0) void openTab();
    }

    /**
     * Shows a tab
     * @param id: string tab id
     */
    async function selectTab(id: string) {
        if (id === activeId) return;
        if (activeId) await setBounds(activeId, false);
        activeId = id;
        address = active?.url ?? '';
        await syncBounds();
    }

    /**
     * Places or hides a tab
     * @param id: string tab id
     * @param show: boolean visible
     */
    async function setBounds(id: string, show: boolean) {
        await invoke('overlay_browser_set_bounds', { tab: id, ...rect(), visible: show }).catch(() => {});
    }

    /**
     * Places the active tab
     */
    async function syncBounds() {
        if (activeId) await setBounds(activeId, visible);
    }

    /**
     * Loads the typed URL
     */
    function navigate() {
        if (!activeId) return;
        const url = toUrl(address);
        address = url;
        void invoke('overlay_browser_navigate', { tab: activeId, url }).catch((e) =>
            console.error('[Overlay] navigation failed:', e)
        );
    }

    /**
     * Back, forward, reload or stop
     * @param name: 'back' | 'forward' | 'reload' | 'stop' action
     */
    function action(name: 'back' | 'forward' | 'reload' | 'stop') {
        if (activeId) void invoke('overlay_browser_action', { tab: activeId, action: name }).catch(() => {});
    }

    // Follow window moves / resizes and visibility changes, one update per frame
    let frame = 0;
    $effect(() => {
        void layoutVersion;
        void visible;
        void clipBottom;
        void edge;
        cancelAnimationFrame(frame);
        frame = requestAnimationFrame(() => void syncBounds());
    });

    onMount(async () => {
        unlisten.push(
            await listen<{ tab: string; url?: string; title?: string; loading?: boolean }>('overlay://browser-tab', (e) => {
                const { tab, url, title, loading } = e.payload;
                tabs = tabs.map((item) =>
                    item.id === tab
                        ? {
                              ...item,
                              url: url ?? item.url,
                              title: title ?? item.title,
                              loading: loading ?? item.loading
                          }
                        : item
                );
                if (tab === activeId && url && document.activeElement?.id !== 'overlay-browser-address') address = url;
            })
        );
        unlisten.push(await listen<string>('overlay://browser-new-tab', (e) => void openTab(e.payload)));
        const observer = new ResizeObserver(() => void syncBounds());
        if (content) observer.observe(content);
        unlisten.push(() => observer.disconnect());
        await openTab();
    });

    onDestroy(() => {
        unlisten.forEach((fn) => fn());
        cancelAnimationFrame(frame);
        for (const tab of tabs) void invoke('overlay_browser_close', { tab: tab.id }).catch(() => {});
    });
</script>

<div class="ob">
    <div class="ob-tabs">
        {#each tabs as tab (tab.id)}
            <div class="ob-tab" class:active={tab.id === activeId}>
                <button type="button" class="ob-tab-title" onclick={() => selectTab(tab.id)} title={tab.title || tab.url}>
                    {#if tab.loading}<span class="ob-spinner" aria-hidden="true"></span>{/if}
                    {tab.title || tab.url.replace(/^https?:\/\//, '')}
                </button>
                <button type="button" class="ob-icon ob-tab-close" onclick={() => closeTab(tab.id)} title={$t('overlay.browser.close_tab')} aria-label={$t('overlay.browser.close_tab')}>
                    <svg viewBox="0 0 12 12" width="9" height="9" aria-hidden="true"><path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
                </button>
            </div>
        {/each}
        <button type="button" class="ob-icon ob-new" onclick={() => openTab()} title={$t('overlay.browser.new_tab')} aria-label={$t('overlay.browser.new_tab')}>
            <svg viewBox="0 0 12 12" width="11" height="11" aria-hidden="true"><path d="M6 1v10M1 6h10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
        </button>
    </div>

    <div class="ob-toolbar">
        <button type="button" class="ob-icon" onclick={() => action('back')} title={$t('overlay.browser.back')} aria-label={$t('overlay.browser.back')}>
            <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M10 3L5 8l5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>
        </button>
        <button type="button" class="ob-icon" onclick={() => action('forward')} title={$t('overlay.browser.forward')} aria-label={$t('overlay.browser.forward')}>
            <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M6 3l5 5-5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>
        </button>
        <button type="button" class="ob-icon" onclick={() => action(active?.loading ? 'stop' : 'reload')} title={active?.loading ? $t('overlay.browser.stop') : $t('overlay.browser.reload')} aria-label={$t('overlay.browser.reload')}>
            {#if active?.loading}
                <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>
            {:else}
                <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M13 8a5 5 0 1 1-1.5-3.5M13 2.5V5h-2.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>
            {/if}
        </button>
        <form class="ob-address" onsubmit={(e) => { e.preventDefault(); navigate(); }}>
            <input
                    id="overlay-browser-address"
                    type="text"
                    bind:value={address}
                    placeholder={$t('overlay.browser.address')}
                    spellcheck="false"
                    autocomplete="off"
                    onfocus={(e) => {
                        // After the click that focused it, selecting right away is undone by the mouse-up
                        const input = e.currentTarget as HTMLInputElement;
                        setTimeout(() => input.select());
                    }}
            />
        </form>
    </div>

    <div class="ob-content" bind:this={content}>
        {#if !visible}
            <div class="ob-covered">{$t('overlay.browser.covered')}</div>
        {/if}
    </div>
</div>

<style>
    .ob {
        display: flex;
        flex-direction: column;
        width: 100%;
        height: 100%;
        background: #12151b;
    }

    .ob-tabs {
        display: flex;
        align-items: center;
        gap: 2px;
        padding: 4px 6px 0;
        background: #0e1116;
        overflow-x: auto;
        scrollbar-width: none;
    }

    .ob-tab {
        display: flex;
        align-items: center;
        max-width: 220px;
        min-width: 90px;
        border-radius: 6px 6px 0 0;
        background: #171b22;
        color: #8f98a0;
    }

    .ob-tab.active {
        background: #1f2530;
        color: #ffffff;
    }

    .ob-tab-title {
        flex: 1;
        min-width: 0;
        display: flex;
        align-items: center;
        gap: 6px;
        margin: 0;
        padding: 7px 4px 7px 10px;
        background: none;
        border: none;
        color: inherit;
        font-size: 0.78rem;
        text-align: left;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        cursor: pointer;
    }

    .ob-spinner {
        width: 10px;
        height: 10px;
        flex-shrink: 0;
        border: 2px solid rgba(102, 192, 244, 0.25);
        border-top-color: #66c0f4;
        border-radius: 50%;
        animation: ob-spin 0.8s linear infinite;
    }

    @keyframes ob-spin {
        to { transform: rotate(360deg); }
    }

    .ob-icon {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 28px;
        height: 28px;
        flex-shrink: 0;
        margin: 0;
        padding: 0;
        background: none;
        border: none;
        border-radius: 4px;
        color: #c6d4df;
        cursor: pointer;
    }

    .ob-icon:hover {
        background: rgba(255, 255, 255, 0.08);
        color: #ffffff;
    }

    .ob-tab-close {
        width: 22px;
        height: 22px;
        margin-right: 4px;
    }

    .ob-toolbar {
        display: flex;
        align-items: center;
        gap: 4px;
        padding: 6px 8px;
        background: #1f2530;
        border-bottom: 1px solid rgba(255, 255, 255, 0.06);
    }

    .ob-address {
        flex: 1;
        margin: 0 0 0 4px;
    }

    .ob-address input {
        width: 100%;
        box-sizing: border-box;
        padding: 6px 10px;
        background: #12151b;
        border: 1px solid rgba(255, 255, 255, 0.1);
        border-radius: 999px;
        color: #ffffff;
        font-size: 0.85rem;
        outline: none;
    }

    .ob-address input:focus {
        border-color: #66c0f4;
    }

    .ob-content {
        position: relative;
        flex: 1;
        min-height: 0;
        background: #12151b;
    }

    .ob-covered {
        position: absolute;
        inset: 0;
        display: flex;
        align-items: center;
        justify-content: center;
        background: #12151b;
        color: #8f98a0;
        font-size: 0.85rem;
        text-align: center;
        padding: 16px;
    }
</style>
