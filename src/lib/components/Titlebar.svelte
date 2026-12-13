<script lang="ts">
    import { getCurrentWindow } from '@tauri-apps/api/window';

    export let showMenu: boolean = true;

    const appWindow = getCurrentWindow();

    /**
     * Minimizes the window
     */
    function minimize() {
        appWindow.minimize();
    }

    /**
     * Maximizes or restores
     */
    function toggleMaximize() {
        appWindow.toggleMaximize();
    }

    /**
     * Closes the window
     */
    function close() {
        appWindow.close();
    }

    /**
     * Drags the window
     * @param e: MouseEvent event
     */
    function handleMouseDown(e: MouseEvent) {
        if (e.button === 0 && !(e.target as HTMLElement).closest('button')) {
            appWindow.startDragging();
        }
    }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
        class="fream-titlebar"
        data-tauri-drag-region
        on:mousedown={handleMouseDown}
>
    <div class="titlebar-left" data-tauri-drag-region>
        <div class="app-logo" data-tauri-drag-region>
            <span class="logo-icon" data-tauri-drag-region>
            </span>
            <span class="app-title" data-tauri-drag-region>FREAM</span>
        </div>

        {#if showMenu}
            <nav class="fream-menu">
                <button class="menu-item" on:click={() => console.log('Fream clicked')}>Fream</button>
                <button class="menu-item" on:click={() => console.log('Anzeige clicked')}>Anzeige</button>
                <button class="menu-item" on:click={() => console.log('Freunde clicked')}>Freunde</button>
                <button class="menu-item" on:click={() => console.log('Spiele clicked')}>Spiele</button>
                <button class="menu-item" on:click={() => console.log('Hilfe clicked')}>Hilfe</button>
            </nav>
        {/if}
    </div>

    <div class="titlebar-center" data-tauri-drag-region></div>

    <div class="titlebar-right" data-pad-skip>
        <button class="window-btn" on:click={minimize} aria-label="Minimieren" title="Minimieren">
            <svg viewBox="0 0 12 12" width="10" height="10"><path d="M1 6h10" stroke="currentColor" stroke-width="1.2"/></svg>
        </button>
        <button class="window-btn" on:click={toggleMaximize} aria-label="Maximieren" title="Maximieren">
            <svg viewBox="0 0 12 12" width="10" height="10"><rect x="1.5" y="1.5" width="9" height="9" fill="none" stroke="currentColor" stroke-width="1.2"/></svg>
        </button>
        <button class="window-btn close-btn" on:click={close} aria-label="Schließen" title="Schließen">
            <svg viewBox="0 0 12 12" width="10" height="10"><path d="M1 1l10 10M11 1L1 11" stroke="currentColor" stroke-width="1.2"/></svg>
        </button>
    </div>
</div>

<style>
    .fream-titlebar {
        height: 32px;
        width: 100%;
        flex-shrink: 0;
        background-color: #171d25;
        display: flex;
        align-items: center;
        justify-content: space-between;
        user-select: none;
        border-bottom: 1px solid #2a3f5a;
        box-sizing: border-box;
        font-family: sans-serif;
        font-size: 11px;
        z-index: 99999;
        cursor: default;
    }

    .titlebar-left {
        display: flex;
        align-items: center;
        height: 100%;
        padding-left: 10px;
        gap: 15px;
    }

    .app-logo {
        display: flex;
        align-items: center;
        gap: 6px;
        color: #66c0f4;
        font-weight: 800;
        letter-spacing: 1px;
    }

    .logo-icon {
        width: 14px;
        height: 14px;
    }

    .fream-menu {
        display: flex;
        align-items: center;
        height: 100%;
    }

    .menu-item {
        background: transparent;
        border: none;
        color: #8f98a0;
        font-size: 11px;
        padding: 0 8px;
        height: 100%;
        cursor: pointer;
        transition: color 0.15s, background 0.15s;
        -webkit-app-region: no-drag;
    }

    .menu-item:hover {
        color: #ffffff;
        background: rgba(255, 255, 255, 0.08);
    }

    .titlebar-center {
        flex: 1;
        height: 100%;
    }

    .titlebar-right {
        display: flex;
        align-items: center;
        height: 100%;
        -webkit-app-region: no-drag;
    }

    .window-btn {
        width: 44px;
        height: 100%;
        background: transparent;
        border: none;
        color: #8f98a0;
        display: flex;
        align-items: center;
        justify-content: center;
        cursor: pointer;
        transition: background 0.15s, color 0.15s;
        -webkit-app-region: no-drag;
    }

    .window-btn:hover {
        background: #212c3d;
        color: #ffffff;
    }

    .window-btn.close-btn:hover {
        background: #e81123;
        color: #ffffff;
    }
</style>