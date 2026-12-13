<script lang="ts">
    /**
     * Toasts with a progress bar while plugin versions are downloaded
     */
    import { t } from '#lib/i18n-helper.ts';
    import { pluginDownloads } from '#lib/plugins/clientPlugins.ts';

    const items = $derived(Object.entries($pluginDownloads));
</script>

{#if items.length > 0}
    <div class="pd-stack">
        {#each items as [id, d] (id)}
            {@const share = d.total > 0 ? Math.min(1, d.received / d.total) : 0}
            <div class="pd-toast" role="status">
                <div class="pd-title">{$t('plugins.downloading', { values: { name: d.name } })}</div>
                <div class="pd-bar"><div class="pd-fill" style="width: {Math.round(share * 100)}%"></div></div>
                <div class="pd-text">{d.total > 0 ? `${Math.round(share * 100)} %` : $t('plugins.download_starting')}</div>
            </div>
        {/each}
    </div>
{/if}

<style>
    .pd-stack {
        position: fixed;
        right: 16px;
        bottom: 16px;
        z-index: 2900;
        display: flex;
        flex-direction: column;
        gap: 8px;
        width: 280px;
    }
    .pd-toast {
        background: #1b2838;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 6px;
        padding: 10px 12px;
        color: #c6d4df;
        box-shadow: 0 8px 24px rgba(0, 0, 0, 0.4);
    }
    .pd-title {
        font-size: 0.85rem;
        color: #fff;
        margin-bottom: 6px;
    }
    .pd-bar {
        height: 4px;
        background: rgba(255, 255, 255, 0.08);
        border-radius: 2px;
        overflow: hidden;
    }
    .pd-fill {
        height: 100%;
        background: #66c0f4;
        transition: width 0.2s;
    }
    .pd-text {
        margin-top: 4px;
        font-size: 0.75rem;
        color: #8f98a0;
        text-align: right;
    }
</style>
