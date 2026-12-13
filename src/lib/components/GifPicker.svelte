<script lang="ts">
    import { createEventDispatcher, onMount } from 'svelte';
    import { t } from 'svelte-i18n';
    import { searchGifs, type GifResult } from '#lib/api/messaging.ts';

    const dispatch = createEventDispatcher<{ select: string; close: void }>();

    let searchQuery = '';
    let gifs: GifResult[] = [];
    let loading = false;
    let errorMessage = '';

    /**
     * Loads GIFs for the search
     */
    async function loadGifs() {
        loading = true;
        errorMessage = '';

        try {
            gifs = await searchGifs(searchQuery);
        } catch (e) {
            console.error('GIF fetch error:', e);
            errorMessage = $t('chat.gif_load_error');
            gifs = [];
        } finally {
            loading = false;
        }
    }

    let searchTimeout: ReturnType<typeof setTimeout>;
    /**
     * Searches after typing
     */
    function handleInput() {
        clearTimeout(searchTimeout);
        searchTimeout = setTimeout(loadGifs, 300);
    }

    /**
     * Sends the chosen GIF
     * @param url: string GIF URL
     */
    function selectGif(url: string) {
        dispatch('select', url);
    }

    /**
     * Action, focuses the input
     * @param node: HTMLInputElement input
     */
    function autoFocus(node: HTMLInputElement) {
        node.focus();
    }

    onMount(() => {
        loadGifs();
    });
</script>

<div class="gif-picker-popover">
    <div class="gif-header">
        <input
                type="text"
                placeholder={$t('chat.search_gifs')}
                bind:value={searchQuery}
                on:input={handleInput}
                use:autoFocus
        />
        <button class="btn-close" on:click={() => dispatch('close')}>✕</button>
    </div>

    <div class="gif-grid">
        {#if loading}
            <div class="gif-status">{$t('chat.loading_gifs')}</div>
        {:else if errorMessage}
            <div class="gif-status error">{errorMessage}</div>
        {:else if gifs.length === 0}
            <div class="gif-status">{$t('chat.no_gifs_found')}</div>
        {:else}
            {#each gifs as gif (gif.id + gif.url)}
                <button class="gif-item" on:click={() => selectGif(gif.url)} title={gif.title}>
                    <img src={gif.previewUrl || gif.url} alt={gif.title} loading="lazy" />
                </button>
            {/each}
        {/if}
    </div>
</div>

<style>
    .gif-picker-popover {
        position: absolute;
        bottom: 60px;
        right: 20px;
        width: 320px;
        height: 380px;
        background: #181b23;
        border: 1px solid rgba(255, 255, 255, 0.15);
        border-radius: 8px;
        box-shadow: 0 10px 30px rgba(0, 0, 0, 0.6);
        display: flex;
        flex-direction: column;
        z-index: 1000;
        overflow: hidden;
    }

    .gif-header {
        display: flex;
        padding: 8px;
        gap: 8px;
        background: #111319;
        border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    }

    .gif-header input {
        flex: 1;
        background: #202430;
        border: 1px solid rgba(255, 255, 255, 0.1);
        border-radius: 4px;
        color: #fff;
        padding: 6px 10px;
        font-size: 13px;
    }

    .gif-header input:focus {
        outline: none;
        border-color: #3b82f6;
    }

    .btn-close {
        background: transparent;
        border: none;
        color: #8a8d9b;
        cursor: pointer;
        font-size: 16px;
        padding: 0 6px;
    }

    .btn-close:hover {
        color: #fff;
    }

    .gif-grid {
        flex: 1;
        overflow-y: auto;
        display: grid;
        grid-template-columns: repeat(2, 1fr);
        gap: 6px;
        padding: 8px;
    }

    .gif-status {
        grid-column: span 2;
        text-align: center;
        color: #8a8d9b;
        padding: 20px;
        font-size: 13px;
    }

    .gif-status.error {
        color: #ef4444;
    }

    .gif-item {
        background: #202430;
        border: none;
        padding: 0;
        cursor: pointer;
        border-radius: 4px;
        overflow: hidden;
        height: 100px;
        transition: transform 0.15s ease, opacity 0.15s ease;
    }

    .gif-item img {
        width: 100%;
        height: 100%;
        object-fit: cover;
        display: block;
    }

    .gif-item:hover {
        opacity: 0.85;
        transform: scale(0.98);
    }
</style>