<script lang="ts">
    import '#lib/styles/navbar.css';
    import { t } from '#lib/i18n-helper.ts';
    import { page } from '$app/state';
    import { goto } from '$app/navigation';
    import { onMount } from 'svelte';
    import { ACTIVE_SERVER_KEY, DEFAULT_SERVER, normalizeServerUrl } from '#lib/tauri/scope.ts';
    import QuickConnectApproveModal from '#lib/components/QuickConnectApproveModal.svelte';
    import { clearPermissions, can } from '#lib/stores/permissionStore.ts';
    import { activePlugins, pluginTitle, clearClientPlugins } from '#lib/plugins/clientPlugins.ts';
    import { uiNavEntries } from '#lib/plugins/uiPlugins.ts';
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import { locale } from 'svelte-i18n';

    let isQuickConnectOpen = false;

    /**
     * Logs out
     */
    function handleLogout() {
        clearPermissions();
        clearClientPlugins();
        localStorage.removeItem("authToken");
        localStorage.removeItem("authExpiry");
        goto('/screens/authentication');
    }

    let currentServer = "";
    let isServerModalOpen = false;
    let newServerInput = "";

    onMount(() => {
        currentServer = localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER;
    });

    /**
     * Opens the server dialog
     */
    function openServerModal() {
        newServerInput = currentServer;
        isServerModalOpen = true;
    }

    /**
     * Closes the server dialog
     */
    function closeServerModal() {
        isServerModalOpen = false;
    }

    /**
     * Switches to the entered server
     */
    function applyServerChange() {
        if (newServerInput && normalizeServerUrl(newServerInput) !== currentServer) {
            const cleanUrl = normalizeServerUrl(newServerInput);
            localStorage.setItem(ACTIVE_SERVER_KEY, cleanUrl);
            localStorage.removeItem("authToken");
            localStorage.removeItem("authExpiry");
            window.location.reload();
        } else {
            closeServerModal();
        }
    }
</script>

<nav class="navbar">
    <ul class="nav-links">
        <li class="nav-item">
            {#if $can('store.view')}
                <a href="/screens/catalog" class="main-link" class:active={page.url.pathname.includes('/screens/catalog')}>{$t('nav.catalog')}</a>
            {/if}
            {#each $uiNavEntries as entry (entry.pluginId + entry.href)}
                <a href={entry.href} class="main-link" class:active={page.url.pathname === entry.href}>{entry.label}</a>
            {/each}
            {#each $activePlugins.filter((p) => p.client.pages.page) as plugin (plugin.id)}
                <a href="/screens/plugin/{plugin.id}" class="main-link" class:active={page.url.pathname === `/screens/plugin/${plugin.id}`}>
                    {pluginTitle(plugin, $locale)}
                </a>
            {/each}
        </li>

        <li class="nav-item">
            <a
                    href="/screens/library"
                    class="main-link"
                    class:active={page.url.pathname.includes('/screens/library')}
            >
                {$t('nav.library')}
            </a>
        </li>

        <li class="nav-item">
            <a
                    href="/screens/profile/me"
                    class="main-link"
                    class:active={page.url.pathname.includes('/screens/profile')}
            >
                {$t('nav.profile')}
            </a>
        </li>

        <li class="nav-item">
            <a
                    href="/screens/settings"
                    class="main-link"
                    class:active={page.url.pathname.includes('/screens/settings')}
            >
                {$t('nav.settings')}
            </a>
        </li>
    </ul>

    <div class="server-switch-container">
        <span class="server-label">{$t('server.label')}: {currentServer}</span>
        <button on:click={openServerModal} class="server-btn">{$t('common.change')}</button>
        {#if $can('account.quickconnect.approve')}
            <button class="server-btn" on:click={() => isQuickConnectOpen = true} title={$t('quick_connect.approve_title')}>{$t('quick-connect')}</button>
        {/if}
        <PluginArea name="navbar.end" />
        <button class="server-btn" on:click={handleLogout}>{$t('nav.logout')}</button>
    </div>
</nav>

{#if isServerModalOpen}
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="modal-overlay" on:click={closeServerModal}>
        <div class="modal-content" on:click|stopPropagation>
            <h2>{$t('server.change')}</h2>

            <div class="modal-input-group">
                <label for="serverInput">{$t('server.url')}</label>
                <input
                        id="serverInput"
                        type="text"
                        bind:value={newServerInput}
                        placeholder="http://localhost:8080"
                        on:keydown={(e) => e.key === 'Enter' && applyServerChange()}
                />
            </div>

            <div class="modal-actions">
                <button class="btn-cancel" on:click={closeServerModal}>{$t('common.cancel')}</button>
                <button class="btn-save" on:click={applyServerChange}>{$t('common.save')}</button>
            </div>
        </div>
    </div>
{/if}

{#if isQuickConnectOpen}
    <QuickConnectApproveModal onClose={() => isQuickConnectOpen = false} />
{/if}
