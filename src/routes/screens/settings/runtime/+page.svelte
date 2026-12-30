<script lang="ts">
    import '#lib/styles/runtime.css';
    import { onMount } from 'svelte';
    import { SvelteSet } from 'svelte/reactivity';
    import { t } from 'svelte-i18n';
    import { installedRuntimes, refreshLibrary } from '#lib/stores/libraryStore.ts';
    import { removeRuntime } from '#lib/tauri/library.ts';
    import { askConfirm, showAlert } from '#lib/dialogs.ts';

    // Runtimes are only downloaded through their executor, executor page: the executor's execution plan holds
    // the ON_RUNTIME_INSTALL steps that set them up, unpacking, commands, files, downloaded on their own
    // those steps would not run

    let localInstalledIds = $derived(new Set(Object.keys($installedRuntimes)));

    // SvelteSet: a plain Set inside $state is not reactive for add/delete
    const uninstallingIds = new SvelteSet<string>();

    onMount(async () => {
        await refreshLibrary();
    });

    /**
     * Deletes a runtime after asking
     * @param id: string runtime id
     * @param label: string shown name
     */
    async function uninstallLocally(id: string, label: string) {
        if (uninstallingIds.has(id)) return;
        const confirmed = await askConfirm(
            $t('runtime.uninstall'),
            $t('runtime.confirm_delete', { values: { runtime: label } }),
            $t('runtime.uninstall'),
            true
        );
        if (!confirmed) return;

        uninstallingIds.add(id);

        try {
            await removeRuntime(id);
            await refreshLibrary();
        } catch (err) {
            console.error("Could not remove local runtime:", err);
            void showAlert($t('common.error'), $t('runtime.delete_error', { values: { error: String(err) } }), $t('common.close'));
        } finally {
            uninstallingIds.delete(id);
        }
    }
</script>

<div class="page-container runtime-view">
    <div class="page-header">
        <div class="header-left">
            <a href="/screens/settings" class="back-link">{$t('common.back')}</a>
            <h2>{$t('runtime.title')}</h2>
        </div>

        <div style="display: flex; gap: 10px; align-items: center;">
            <a href="/screens/settings/executors" class="btn-action" style="text-decoration: none; background: #2a475e; color: #66c0f4; margin-top: 0;">
                {$t('runtime.to_executors')}
            </a>
        </div>
    </div>

    <p class="runtime-hint">{$t('runtime.download_hint')}</p>

    <section class="info-section settings-section" style="background: #171a21; padding: 20px 25px; border-radius: 4px; border: 1px solid rgba(255, 255, 255, 0.05); margin-top: 20px;">
        <h2 style="color: #66c0f4; font-size: 1.05rem; text-transform: uppercase; letter-spacing: 1px; border-bottom: 1px solid rgba(255, 255, 255, 0.08); padding-bottom: 10px; margin-top: 0; margin-bottom: 20px;">{$t('runtime.installed')}</h2>
        <div class="settings-list">
            {#if localInstalledIds.size === 0}
                <p class="empty-state">{$t('runtime.empty')}</p>
            {/if}
            {#each Object.entries($installedRuntimes) as [id, runtime] (id)}
                {@const displayLabel = runtime.name ? `${runtime.name} (${runtime.version})` : runtime.version}
                <div class="setting-row">
                    <div class="setting-label">
                        <span class="runtime-version">{displayLabel}</span>
                        <span class="runtime-kind">{runtime.kind}</span>
                    </div>
                    <div class="setting-control" style="display: flex; gap: 8px;">
                        <button
                                class="btn-action btn-remove"
                                disabled={uninstallingIds.has(id)}
                                onclick={() => uninstallLocally(id, displayLabel)}
                        >
                            {uninstallingIds.has(id) ? $t('runtime.uninstalling') : $t('runtime.uninstall')}
                        </button>
                    </div>
                </div>
            {/each}
        </div>
    </section>
</div>

<style>
    .runtime-hint {
        margin: 12px 0 0;
        font-size: 0.85rem;
        color: #8f98a0;
    }
</style>
