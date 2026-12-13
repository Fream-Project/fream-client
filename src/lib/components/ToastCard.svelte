<script context="module" lang="ts">
    const svgPaperclip = `<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align: -2px; margin-right: 5px; display: inline-block;"><path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57a4 4 0 1 1 5.66 5.66l-8.59 8.58a2 2 0 0 1-2.83-2.83l7.88-7.88"/></svg>`;
    const svgImage = `<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align: -2px; margin-right: 5px; display: inline-block;"><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/></svg>`;
    const svgVideo = `<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align: -2px; margin-right: 5px; display: inline-block;"><path d="m16 13 5.223 3.482a.5.5 0 0 0 .777-.416V7.934a.5.5 0 0 0-.777-.416L16 11"/><rect width="14" height="12" x="2" y="6" rx="2"/></svg>`;
    const svgAudio = `<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align: -2px; margin-right: 5px; display: inline-block;"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>`;
    const svgFile = `<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align: -2px; margin-right: 5px; display: inline-block;"><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><polyline points="14 2 14 8 20 8"/></svg>`;

    /**
     * Fixed icons for the detail line, never user content
     */
    export const DETAIL_ICONS = {
        paperclip: svgPaperclip,
        image: svgImage,
        video: svgVideo,
        audio: svgAudio,
        file: svgFile
    } as const;
    export type DetailIcon = keyof typeof DETAIL_ICONS;

    /**
     * A notification, serializable: the in-game overlay shows the client's notifications too
     */
    export interface ToastData {
        id: string;
        username: string;
        action: string;
        /**
         * Plain text, may come from other users: rendered as text, never as HTML
         */
        detail: string;
        detailIcon?: DetailIcon;
        statusClass: 'in-game' | 'online' | 'offline';
        avatarUrl?: string | null;
        /**
         * Sender: shows their picture with frame
         */
        userId?: string;
        /**
         * Has a click action, the toast closes on click
         */
        clickable?: boolean;
    }
</script>

<script lang="ts">
    import { t } from 'svelte-i18n';
    import UserAvatar from '#lib/components/UserAvatar.svelte';

    export let toast: ToastData;
    export let onclick: () => void = () => {};
</script>

<div
        class="fream-toast-card"
        class:clickable={!!toast.clickable}
        role="button"
        tabindex="0"
        title={toast.clickable ? $t('notification.click_to_open') : undefined}
        on:click={onclick}
        on:keydown={(e) => (e.key === 'Enter' || e.key === ' ') && onclick()}
>
    <div class="toast-avatar-container">
        {#if toast.userId}
            <UserAvatar userId={toast.userId} name={toast.username} size={36} rounded={false} />
        {:else if toast.avatarUrl}
            <img src={toast.avatarUrl} alt={toast.username} class="toast-avatar toast-avatar-img" />
        {:else}
            <div class="toast-avatar">{toast.username.charAt(0).toUpperCase()}</div>
        {/if}
        <div class="toast-status-bar {toast.statusClass}"></div>
    </div>
    <div class="toast-details">
        <div class="toast-username">{toast.username}</div>
        <div class="toast-action">{toast.action}</div>
        {#if toast.detail}
            <div class="toast-subtext {toast.statusClass}">
                {#if toast.detailIcon}{@html DETAIL_ICONS[toast.detailIcon]}{/if}{toast.detail}
            </div>
        {/if}
    </div>
</div>
