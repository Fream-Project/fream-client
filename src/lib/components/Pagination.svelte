<script lang="ts">
    import { t } from 'svelte-i18n';

    /**
     * Page navigation under a list, previous, page numbers, next and entries per page
     * Page sizes 10, 20, 50, 100, 200 or 0 for all, `page` starts at 1
     */
    let {
        total,
        page = $bindable(1),
        pageSize = $bindable(50),
        scrollTarget = undefined
    }: {
        total: number;
        page?: number;
        pageSize?: number;
        /**
         * Scrolled into view after changing the page, top of the list
         */
        scrollTarget?: HTMLElement;
    } = $props();

    const SIZES = [10, 20, 50, 100, 200, 0];

    const pageCount = $derived(pageSize > 0 ? Math.max(1, Math.ceil(total / pageSize)) : 1);
    const first = $derived(total === 0 ? 0 : pageSize > 0 ? (page - 1) * pageSize + 1 : 1);
    const last = $derived(pageSize > 0 ? Math.min(total, page * pageSize) : total);

    /**
     * Page numbers to show: first, last and two around the current page, gaps as null
     */
    const pages = $derived.by(() => {
        const wanted = new Set([1, pageCount, page - 2, page - 1, page, page + 1, page + 2]);
        const sorted = [...wanted].filter((p) => p >= 1 && p <= pageCount).sort((a, b) => a - b);
        const out: (number | null)[] = [];
        sorted.forEach((p, i) => {
            if (i > 0 && p - sorted[i - 1] > 1) out.push(null);
            out.push(p);
        });
        return out;
    });

    // Fewer entries than before, filter, other page size: stay on an existing page
    $effect(() => {
        if (page > pageCount) page = pageCount;
        if (page < 1) page = 1;
    });

    /**
     * Goes to a page
     * @param p: number page
     */
    function goTo(p: number) {
        const next = Math.min(Math.max(1, p), pageCount);
        if (next === page) return;
        page = next;
        scrollTarget?.scrollIntoView({ block: 'start', behavior: 'smooth' });
    }

    /**
     * Changes the page size
     * @param e: Event event
     */
    function onSizeChange(e: Event) {
        pageSize = Number((e.currentTarget as HTMLSelectElement).value);
        page = 1;
    }
</script>

{#if total > 0}
    <nav class="pg" aria-label={$t('pagination.label')}>
        <span class="pg-range">{$t('pagination.range', { values: { first, last, total } })}</span>

        {#if pageCount > 1}
            <div class="pg-pages">
                <button
                        type="button"
                        class="pg-btn"
                        disabled={page <= 1}
                        onclick={() => goTo(page - 1)}
                        title={$t('pagination.previous')}
                        aria-label={$t('pagination.previous')}
                >
                    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M10 3L5 8l5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>
                </button>
                {#each pages as p, i (p ?? `gap-${i}`)}
                    {#if p === null}
                        <span class="pg-gap" aria-hidden="true">...</span>
                    {:else}
                        <button
                                type="button"
                                class="pg-btn"
                                class:active={p === page}
                                aria-current={p === page ? 'page' : undefined}
                                onclick={() => goTo(p)}
                        >{p}</button>
                    {/if}
                {/each}
                <button
                        type="button"
                        class="pg-btn"
                        disabled={page >= pageCount}
                        onclick={() => goTo(page + 1)}
                        title={$t('pagination.next')}
                        aria-label={$t('pagination.next')}
                >
                    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M6 3l5 5-5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>
                </button>
            </div>
        {/if}

        <label class="pg-size">
            <span>{$t('pagination.per_page')}</span>
            <select class="form-input" onchange={onSizeChange}>
                {#each SIZES as size}
                    <option value={size} selected={size === pageSize}>{size === 0 ? $t('pagination.all') : size}</option>
                {/each}
            </select>
        </label>
    </nav>
{/if}

<style>
    .pg {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        margin: 24px 0 8px;
        padding: 12px 0;
        border-top: 1px solid rgba(255, 255, 255, 0.06);
        color: #8f98a0;
        font-size: 0.85rem;
    }

    .pg-pages {
        display: flex;
        align-items: center;
        gap: 4px;
    }

    .pg-btn {
        min-width: 32px;
        height: 32px;
        margin: 0;
        padding: 0 8px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        background: rgba(255, 255, 255, 0.05);
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 4px;
        color: #c6d4df;
        font-size: 0.85rem;
        cursor: pointer;
    }

    .pg-btn:hover:not(:disabled) {
        background: rgba(102, 192, 244, 0.15);
        border-color: rgba(102, 192, 244, 0.4);
    }

    .pg-btn.active {
        background: #66c0f4;
        border-color: #66c0f4;
        color: #0e141b;
        font-weight: 600;
    }

    .pg-btn:disabled {
        opacity: 0.35;
        cursor: default;
    }

    .pg-gap {
        padding: 0 4px;
    }

    .pg-size {
        display: inline-flex;
        align-items: center;
        gap: 8px;
    }

    .pg-size select {
        width: auto;
        min-width: 80px;
        padding-top: 6px;
        padding-bottom: 6px;
    }
</style>
