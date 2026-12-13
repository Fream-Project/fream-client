<script lang="ts">
    import { t } from 'svelte-i18n';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import ProfileMediaView from '#lib/components/ProfileMediaView.svelte';
    import { profileMediaSource, type ProfileMediaRef } from '#lib/users.ts';

    /**
     * The small user card: card background, picture with frame, name and status, used by the hover card and the
     * preview on the profile edit page
     */
    let {
        userId,
        name,
        online,
        playingGameTitle = null,
        background = null
    }: {
        userId: string;
        name: string;
        online: boolean;
        playingGameTitle?: string | null;
        background?: ProfileMediaRef | null;
    } = $props();

    const status = $derived(playingGameTitle ? 'in-game' : online ? 'online' : 'offline');
</script>

<div class="ucv" class:has-bg={!!background}>
    <ProfileMediaView source={profileMediaSource(background)} soundControl="overlay" />
    <div class="ucv-shade"></div>
    <div class="ucv-content">
        <UserAvatar {userId} {name} size={64} rounded={false} />
        <div class="ucv-text">
            <div class="ucv-name">{name}</div>
            <div class="ucv-status {status}">
                {#if playingGameTitle}
                    {$t('profile.in_game')}: {playingGameTitle}
                {:else if online}
                    {$t('profile.online')}
                {:else}
                    {$t('profile.offline')}
                {/if}
            </div>
        </div>
    </div>
</div>

<style>
    .ucv {
        position: relative;
        width: 300px;
        min-height: 104px;
        background: linear-gradient(135deg, #1f2a38 0%, #171a21 100%);
        border: 1px solid rgba(255, 255, 255, 0.1);
        border-radius: 6px;
        overflow: hidden;
        box-shadow: 0 12px 30px rgba(0, 0, 0, 0.6);
    }

    /* Keeps name and status readable on bright backgrounds; lets the background show at the top. */
    .ucv-shade {
        position: absolute;
        inset: 0;
        pointer-events: none;
        background: linear-gradient(to top, rgba(10, 12, 16, 0.85) 0%, rgba(10, 12, 16, 0.25) 70%, transparent 100%);
    }

    .ucv:not(.has-bg) .ucv-shade {
        display: none;
    }

    .ucv-content {
        position: relative;
        z-index: 1;
        display: flex;
        align-items: center;
        gap: 16px;
        padding: 20px 18px;
        pointer-events: none;
    }

    .ucv-text {
        min-width: 0;
    }

    .ucv-name {
        color: #ffffff;
        font-size: 1.05rem;
        font-weight: 700;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        text-shadow: 0 1px 3px rgba(0, 0, 0, 0.8);
    }

    .ucv-status {
        margin-top: 4px;
        font-size: 0.82rem;
        text-shadow: 0 1px 3px rgba(0, 0, 0, 0.8);
    }

    .ucv-status.online { color: #57cbde; }
    .ucv-status.in-game { color: #a3cf06; }
    .ucv-status.offline { color: #8f98a0; }
</style>
