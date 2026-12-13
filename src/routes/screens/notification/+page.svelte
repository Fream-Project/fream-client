<script lang="ts">
    import { onMount } from 'svelte';
    import { page } from '$app/state';
    import { getCurrentWindow } from '@tauri-apps/api/window';

    /**
     * Shown notification
     */
    interface ToastItem {
        username: string;
        action: string;
        detail: string;
        statusClass: string;
    }

    let items: ToastItem[] = [];

    /**
     * Closes the window without toasts
     */
    async function closeWindowIfEmpty() {
        if (items.length === 0) {
            const appWindow = getCurrentWindow();
            await appWindow.close();
        }
    }

    /**
     * Removes a toast
     * @param index: number index
     */
    async function removeToast(index: number) {
        items = items.filter((_, i) => i !== index);
        await closeWindowIfEmpty();
    }

    onMount(() => {
        const rawItems = page.url.searchParams.get('items');
        if (rawItems) {
            try {
                items = JSON.parse(decodeURIComponent(rawItems));
            } catch (e) {
                console.error('Failed to parse notification items', e);
            }
        } else {
            const username = page.url.searchParams.get('username') || '';
            const action = page.url.searchParams.get('action') || '';
            const detail = page.url.searchParams.get('detail') || '';
            const statusClass = page.url.searchParams.get('statusClass') || 'online';
            if (username || action) {
                items = [{ username, action, detail, statusClass }];
            }
        }

        const timer = setTimeout(async () => {
            const appWindow = getCurrentWindow();
            await appWindow.close();
        }, 5000);

        return () => clearTimeout(timer);
    });
</script>

<div class="notifications-wrapper">
    {#each items as item, index}
        <div
                class="fream-toast {item.statusClass}"
                role="button"
                tabindex="0"
                on:click={() => removeToast(index)}
                on:keydown={(e) => e.key === 'Enter' && removeToast(index)}
        >
            <div class="toast-glow-bar"></div>
            <div class="toast-avatar-container">
                <div class="toast-avatar">
                    <span>{item.username ? item.username.charAt(0).toUpperCase() : 'U'}</span>
                </div>
                <div class="status-indicator {item.statusClass}"></div>
            </div>
            <div class="toast-content">
                <div class="toast-header">
                    <span class="username">{item.username}</span>
                    <span class="action-text">{item.action}</span>
                </div>
                {#if item.detail}
                    <div class="toast-detail">{item.detail}</div>
                {/if}
            </div>
        </div>
    {/each}
</div>

<style>
    :global(html), :global(body), :global(#app), :global(body > div) {
        margin: 0 !important;
        padding: 0 !important;
        background: transparent !important;
        background-color: transparent !important;
        overflow: hidden !important;
        user-select: none;
    }

    .notifications-wrapper {
        display: flex;
        flex-direction: column;
        gap: 10px;
        width: 100%;
        box-sizing: border-box;
        background: transparent !important;
        padding: 10px;
        margin: 0;
    }

    .fream-toast {
        position: relative;
        box-sizing: border-box;
        width: 330px;
        height: 72px;
        background: linear-gradient(135deg, rgba(27, 40, 56, 0.95) 0%, rgba(23, 26, 33, 0.98) 100%);
        border: 1px solid rgba(102, 192, 244, 0.2);
        border-radius: 4px;
        padding: 12px 14px;
        display: flex;
        align-items: center;
        gap: 14px;
        color: #ffffff;
        font-family: "Motiva Sans", Arial, sans-serif;
        box-shadow: 0 8px 24px rgba(0, 0, 0, 0.6), inset 0 1px 0 rgba(255, 255, 255, 0.05);
        cursor: pointer;
        overflow: hidden;
        transition: transform 0.1s ease, border-color 0.15s ease, background 0.15s ease;
    }

    .fream-toast:hover {
        transform: translateY(-1px);
        border-color: rgba(102, 192, 244, 0.5);
        background: linear-gradient(135deg, rgba(32, 48, 67, 0.98) 0%, rgba(27, 31, 39, 0.99) 100%);
    }

    .toast-glow-bar {
        position: absolute;
        left: 0;
        top: 0;
        bottom: 0;
        width: 4px;
        background: #66c0f4;
    }

    .fream-toast.in-game .toast-glow-bar { background: #a855f7; }
    .fream-toast.offline .toast-glow-bar { background: #4e5665; }

    .toast-avatar-container {
        position: relative;
        width: 44px;
        height: 44px;
        flex-shrink: 0;
    }

    .toast-avatar {
        width: 100%;
        height: 100%;
        border-radius: 3px; /* square avatars with slightly rounded corners */
        background: #2a475e;
        border: 1px solid rgba(255, 255, 255, 0.1);
        display: flex;
        align-items: center;
        justify-content: center;
        font-weight: 700;
        font-size: 18px;
        color: #c7d5e0;
    }

    .status-indicator {
        position: absolute;
        right: -2px;
        bottom: -2px;
        width: 12px;
        height: 12px;
        border-radius: 50%;
        border: 2px solid #171a21;
        background: #5c7e10; /* online green */
    }

    .status-indicator.in-game { background: #66c0f4; /* in-game blue */ }
    .status-indicator.offline { background: #4e5665; }

    .toast-content {
        display: flex;
        flex-direction: column;
        justify-content: center;
        overflow: hidden;
        width: 100%;
    }

    .toast-header {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
        font-size: 13px;
        line-height: 1.3;
        align-items: baseline;
    }

    .username {
        font-weight: 700;
        color: #ffffff;
        letter-spacing: 0.3px;
    }

    .action-text {
        color: #8fb3de;
        font-size: 12px;
    }

    .toast-detail {
        font-size: 12px;
        color: #acb2b8;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
        margin-top: 3px;
    }
</style>