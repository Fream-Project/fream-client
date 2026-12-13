<script lang="ts">
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import { can } from '#lib/stores/permissionStore.ts';
    import '#lib/styles/profile.css';
    import CommentsSection from '#lib/components/CommentsSection.svelte';
    import UserSearchModal from '#lib/components/UserSearchModal.svelte';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import ProfileMediaView from '#lib/components/ProfileMediaView.svelte';
    import { userCard } from '#lib/userCard.ts';
    import { profileMediaSource, userSummaries, resolveUsers, fetchUserCard, invalidateUserCard } from '#lib/users.ts';
    import { onMount, onDestroy } from 'svelte';
    import { t } from '#lib/i18n-helper.ts';
    import { goto } from '$app/navigation';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import {
        fetchMyProfile, fetchAllGames, getBannerUrl,
        handleFriendRequest, removeFriend
    } from '#lib/api.ts';
    import type { UserProfile, GameData } from '#lib/types.ts';

    let profile: UserProfile | null = null;
    let allGames: Map<string, GameData> = new Map();
    let enrichedGames: any[] = [];
    let friendsData: any[] = [];
    let friendRequests: any[] = [];
    let currentlyPlayingGame: any = null;
    let unlistenSystem: UnlistenFn | null = null;
    // Set when the profile could not be loaded, e.g. the backend is not reachable
    let errorMsg = '';

    // User search, find people, send friend requests
    let showSearchModal = false;

    $: profileBackground = profileMediaSource((profile as any)?.profileBackground);

    onMount(async () => {
        await loadData();

        unlistenSystem = await listen('fream://system-event', () => {
            void loadData();
        });
    });

    onDestroy(() => {
        if (unlistenSystem) unlistenSystem();
    });

    /**
     * Shows the page as soon as the own profile is there, the game catalog, titles, names / pictures and the
     * friends' status load in parallel and fill in when they arrive
     */
    async function loadData() {
        const catalogReady = allGames.size > 0
            ? Promise.resolve()
            : fetchAllGames()
                .then(games => {
                    games.forEach(g => allGames.set(g.id, g));
                })
                .catch(e => console.error('Failed to load game catalog:', e));

        let loaded: UserProfile;
        try {
            loaded = await fetchMyProfile();
        } catch (e) {
            console.error('Failed to load profile data:', e);
            errorMsg = $t('error.connection_error');
            return;
        }
        errorMsg = '';
        profile = loaded;
        enrichGames(loaded);

        const friendIds: string[] = (loaded.friends || []).map((f: any) => f.friendUUID);
        const requestIds: string[] = loaded.incomingFriendRequests || [];
        void resolveUsers([...friendIds, ...requestIds]);

        friendsData = (loaded.friends || []).map((f: any) => ({ ...f, online: false, playingGameTitle: null }));
        friendRequests = requestIds.map(uuid => ({ uuid }));

        // Online state / game of every friend, in parallel, each row updates on its own
        for (const id of friendIds) {
            invalidateUserCard(id);
            fetchUserCard(id)
                .then(card => {
                    friendsData = friendsData.map(f => f.friendUUID === id
                        ? { ...f, online: card.online, playingGameTitle: card.playingGameTitle }
                        : f);
                })
                .catch(() => {});
        }

        await catalogReady;
        enrichGames(loaded);
    }

    /**
     * Owned games with their catalog data, playing first, then most recent
     * @param loaded: UserProfile
     */
    function enrichGames(loaded: UserProfile) {
        enrichedGames = (loaded.ownedGames || []).map((og: any) => {
            const game = allGames.get(og.gameUUID);
            const sortDate = og.lastPlayed ? new Date(og.lastPlayed) : new Date(og.boughtDateTime);
            return { ...og, game, sortDate };
        }).sort((a: any, b: any) => {
            if (a.playing && !b.playing) return -1;
            if (!a.playing && b.playing) return 1;
            return b.sortDate.getTime() - a.sortDate.getTime();
        });
        currentlyPlayingGame = enrichedGames.find(eg => eg.playing);
    }

    /**
     * Opens the user search
     */
    function openSearchModal() {
        showSearchModal = true;
    }

    /**
     * Playtime in hours
     * @param playtimeMinutes: string | number minutes
     * @return string Text
     */
    function formatHours(playtimeMinutes: string | number): string {
        const mins = typeof playtimeMinutes === 'number' ? playtimeMinutes : parseFloat(playtimeMinutes || '0');
        if (isNaN(mins) || mins <= 0) return '0';
        const hrs = mins / 60;
        return hrs < 0.1 ? '0.1' : hrs.toFixed(1);
    }

    /**
     * Date as text
     * @param dateString: string ISO date
     * @return Text
     */
    function formatDate(dateString?: string) {
        if (!dateString) return '';
        const d = new Date(dateString);
        if (isNaN(d.getTime())) return '';
        return d.toLocaleDateString();
    }
</script>

<!-- User search -->
{#if showSearchModal && profile}
    <UserSearchModal
            selfId={profile.uuid}
            friendIds={(profile.friends || []).map((f: any) => f.friendUUID)}
            incomingIds={profile.incomingFriendRequests || []}
            outgoingIds={profile.outgoingFriendRequests || []}
            onClose={() => showSearchModal = false}
            onChanged={loadData}
            onOpenProfile={(id) => { showSearchModal = false; goto(`/screens/profile/${id}`); }}
    />
{/if}

<div class="profile-page" class:has-background={!!profileBackground}>
    {#if profileBackground}
        <div class="profile-bg-layer">
            <ProfileMediaView source={profileBackground} soundControl="corner" />
            <div class="profile-bg-shade"></div>
        </div>
    {/if}
<div class="profile-container">
    <PluginArea name="profile.top" />
    {#if profile}
        <div class="profile-header has-edit-corner">
            <button class="btn-icon-only profile-edit-corner" on:click={() => goto('/screens/profile/edit')} title={$t('profile.edit_profile')} aria-label={$t('profile.edit_profile')}>
                <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M12 20h9"/>
                    <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/>
                </svg>
            </button>
            <div class="avatar-large-wrap">
                <UserAvatar userId={profile.uuid} name={profile.username} size={120} rounded={false} />
            </div>

            <div class="header-info">
                <div class="header-info-title-row">
                    <h1>{profile.username}</h1>
                </div>

                <div class="status-indicator-row" style="margin-top: 6px;">
                    {#if currentlyPlayingGame}
                        <span class="status-badge in-game" style="color: #60a5fa; font-weight: 600;">
                            {$t('profile.in_game')}: {currentlyPlayingGame.game?.title || $t('common.unknown')}
                        </span>
                    {:else if profile.online}
                        <span class="status-badge online" style="color: #10b981; font-weight: 600;">
                            {$t('profile.online')}
                        </span>
                    {:else}
                        <span class="status-badge offline" style="color: #64748b;">
                            {$t('profile.offline')}
                        </span>
                    {/if}
                </div>

                <p class="profile-desc-text" style="margin-top: 10px;">{profile.description || ''}</p>
            </div>
        </div>

        <div class="profile-content">
            <div class="main-column">
                <div class="section-title">{$t('profile.recent_activity')}</div>

                {#if enrichedGames.length === 0}
                    <div class="empty-state">{$t('profile.no_activity')}</div>
                {/if}

                {#each enrichedGames as eg}
                    {#if eg.game}
                        <a href="/screens/catalog/game/{eg.game.id}" class="activity-card" class:is-playing={eg.playing}>
                            <img src={getBannerUrl(eg.game.bannerMediaId || eg.game.bannerID, eg.game.coverMediaId || eg.game.coverID)} alt={eg.game.title} class="game-img" />
                            <div class="game-info">
                                <div class="game-title">{eg.game.title}</div>
                                <div class="game-stats">
                                    <span class="hours">{formatHours(eg.playtimeMinutes)} {$t('profile.hours_total')}</span>
                                    <span class="last-played">
                                        {#if eg.playing}
                                            <strong style="color: #60a5fa;">{$t('chat.in_game')}</strong>
                                        {:else if eg.lastPlayed}
                                            {$t('profile.last_played')} {formatDate(eg.lastPlayed)}
                                        {:else}
                                            {$t('profile.bought_on')} {formatDate(eg.boughtDateTime)}
                                        {/if}
                                    </span>
                                </div>
                            </div>
                        </a>
                    {/if}
                {/each}

                {#if profile && profile.uuid}
                    <CommentsSection targetUUID={profile.uuid} />
                {/if}
            </div>

            <div class="sidebar-column">
                <div class="stats-box">
                    <div class="stat-item">
                        <span>{$t('profile.games')}</span>
                        <span class="stat-number">{profile.ownedGames.length}</span>
                    </div>
                    <div class="stat-item">
                        <span>{$t('profile.comments')}</span>
                        <span class="stat-number">{profile.commentCount || 0}</span>
                    </div>
                </div>

                {#if friendRequests.length > 0}
                    <div class="section-title warning">{$t('profile.incoming_requests')}</div>
                    <div class="friends-list" style="margin-bottom: 30px;">
                        {#each friendRequests as req}
                            <div class="friend-item">
                                <UserAvatar userId={req.uuid} size={36} rounded={false} />
                                <div class="friend-details">
                                    <a href="/screens/profile/{req.uuid}" class="friend-name" use:userCard={req.uuid}>{$userSummaries[req.uuid]?.name ?? ''}</a>
                                </div>
                                <button
                                        class="btn-icon accept"
                                        title={$t('profile.accept')}
                                        on:click={async () => { await handleFriendRequest(req.uuid, 'accept'); await loadData(); }}
                                    aria-label={$t('profile.accept')}
                                >
                                    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>
                                </button>
                                <button
                                        class="btn-icon decline"
                                        title={$t('profile.decline')}
                                        on:click={async () => { await handleFriendRequest(req.uuid, 'decline'); await loadData(); }}
                                    aria-label={$t('profile.decline')}
                                >
                                    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>
                                </button>
                            </div>
                        {/each}
                    </div>
                {/if}

                <div class="section-title section-title-row">
                    <span>{$t('profile.friends')} <span class="count">{friendsData.length}</span></span>
                    <button class="btn-icon-only" on:click={openSearchModal} disabled={!$can('users.search')} title={$t('profile.find_friends')} aria-label={$t('profile.find_friends')}>
                        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                            <circle cx="11" cy="11" r="7"/>
                            <path d="M20 20l-3.5-3.5"/>
                        </svg>
                    </button>
                </div>
                <div class="friends-list">
                    {#each friendsData as friend}
                        <div class="friend-item">
                            <UserAvatar userId={friend.friendUUID} size={36} rounded={false} />
                            <div class="friend-details">
                                <a href="/screens/profile/{friend.friendUUID}" class="friend-name" use:userCard={friend.friendUUID}>{$userSummaries[friend.friendUUID]?.name ?? ''}</a>
                                <div class="friend-status">
                                    {#if friend.playingGameTitle}
                                        <span class="status-text in-game">{$t('profile.in_game')}: {friend.playingGameTitle}</span>
                                    {:else if friend.online}
                                        <span class="status-text online">{$t('profile.online')}</span>
                                    {:else}
                                        <span class="status-text offline">{$t('profile.offline')}</span>
                                    {/if}
                                </div>
                            </div>
                            <button class="btn-remove" on:click={async () => { await removeFriend(friend.friendUUID); await loadData(); }} title={$t('profile.remove_friend')} aria-label={$t('profile.remove_friend')}>
                                <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>
                            </button>
                        </div>
                    {/each}
                </div>
            </div>
        </div>
    {:else if errorMsg}
        <div class="error-state">
            <p>{errorMsg}</p>
            <button class="btn-action" on:click={loadData}>{$t('catalog.retry')}</button>
        </div>
    {:else}
        <div class="loading-state">
            <div class="spinner"></div>
        </div>
    {/if}
</div>
</div>
