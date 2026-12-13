<script lang="ts">
    import '#lib/styles/profile.css';
    import CommentsSection from '#lib/components/CommentsSection.svelte';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import ProfileMediaView from '#lib/components/ProfileMediaView.svelte';
    import { userCard } from '#lib/userCard.ts';
    import { profileMediaSource, userSummaries, resolveUsers } from '#lib/users.ts';
    import { page } from '$app/state';
    import { afterNavigate, goto } from '$app/navigation';
    import { onMount, onDestroy } from 'svelte';
    import { t } from '#lib/i18n-helper.ts';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import {
        fetchUserProfile, fetchAllGames, getBannerUrl,
        sendFriendRequest
    } from '#lib/api.ts';
    import type { UserProfile, GameData } from '#lib/types.ts';

    let profile: UserProfile | null = null;
    let allGames: Map<string, GameData> = new Map();
    let enrichedGames: any[] = [];
    let friendsData: any[] = [];
    let currentlyPlayingGame: any = null;
    let unlistenSystem: UnlistenFn | null = null;
    // Set when the profile could not be loaded, e.g. the backend is not reachable
    let errorMsg = '';

    $: profileBackground = profileMediaSource((profile as any)?.profileBackground);

    /**
     * Id of the shown profile. This component uses $: statements, they do not follow `page` from $app/state,
     * so the id is copied after every navigation, also from one profile to the next
     */
    let profileId = page.params.id;
    afterNavigate(() => {
        profileId = page.params.id;
    });

    $: if (profileId) {
        loadProfile(profileId);
    }

    /**
     * Shows the profile as soon as it is there, game titles fill in once the, shared catalog is loaded
     * @param uuid: string
     */
    async function loadProfile(uuid: string) {
        const catalogReady = allGames.size > 0
            ? Promise.resolve()
            : fetchAllGames()
                .then(games => {
                    games.forEach(g => allGames.set(g.id, g));
                })
                .catch(e => console.error('Failed to fetch games catalog:', e));

        try {
            const fetchedProfile = await fetchUserProfile(uuid);

            if (fetchedProfile.myProfile) {
                goto('/screens/profile/me');
                return;
            }

            errorMsg = '';
            profile = fetchedProfile;
            enrichGames(fetchedProfile);

            // Names / pictures come from the shared user cache, no full profile per friend
            friendsData = fetchedProfile.friends || [];
            void resolveUsers(friendsData.map((f: any) => f.friendUUID));

            await catalogReady;
            if (profile === fetchedProfile) enrichGames(fetchedProfile);
        } catch (e) {
            console.error('Failed to load profile:', e);
            // Another profile than the shown one failed: drop the old one, else it stays visible under the new id
            if (profile?.uuid !== uuid) profile = null;
            errorMsg = $t('error.connection_error');
        }
    }

    /**
     * Owned games with their catalog data, playing first, then most recent
     * @param fetchedProfile: UserProfile
     */
    function enrichGames(fetchedProfile: UserProfile) {
        enrichedGames = (fetchedProfile.ownedGames || []).map((og: any) => {
            const game = allGames.get(og.gameUUID);
            const sortDate = og.lastPlayed ? new Date(og.lastPlayed) : new Date(og.boughtDateTime);
            return { ...og, game, sortDate };
        }).sort((a: any, b: any) => {
            if (a.playing && !b.playing) return -1;
            if (!a.playing && b.playing) return 1;
            return b.sortDate.getTime() - a.sortDate.getTime();
        });
        currentlyPlayingGame = fetchedProfile.isAlreadyMyFriend ? enrichedGames.find(eg => eg.playing) : null;
    }

    /**
     * Sends a friend request
     */
    async function handleAddFriend() {
        if (!profileId) return;
        try {
            await sendFriendRequest(profileId);
            if (profile) profile.isAlreadyRequested = true;
        } catch (e) {
            console.error('Failed to send friend request:', e);
        }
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
     * @return string Text
     */
    function formatDate(dateString?: string): string {
        if (!dateString) return '';
        const date = new Date(dateString);
        if (isNaN(date.getTime())) return '';

        const timezone = localStorage.getItem('app_timezone') || 'Europe/Berlin';
        let countryCode = localStorage.getItem('country_code') || '';

        if (countryCode.length !== 2) {
            countryCode = $t('short_lang') === 'de' ? 'DE' : 'US';
        }

        const localeTag = `${$t('short_lang')}-${countryCode}`;

        return date.toLocaleDateString(localeTag, {
            day: '2-digit',
            month: 'short',
            year: 'numeric',
            hour: '2-digit',
            minute: '2-digit',
            timeZone: timezone
        });
    }

    onMount(async () => {
        unlistenSystem = await listen('fream://system-event', () => {
            if (profileId) {
                loadProfile(profileId);
            }
        });
    });

    onDestroy(() => {
        if (unlistenSystem) unlistenSystem();
    });
</script>

<div class="profile-page" class:has-background={!!profileBackground}>
    {#if profileBackground}
        <div class="profile-bg-layer">
            <ProfileMediaView source={profileBackground} soundControl="corner" />
            <div class="profile-bg-shade"></div>
        </div>
    {/if}
<div class="profile-container">
    <div class="top-bar">
        <a href="/screens/profile/me" class="back-link">
            <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" style="vertical-align: -1px; margin-right: 4px;"><path d="M10 3L5 8l5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>{$t('profile.back_to_my_profile')}
        </a>
    </div>

    {#if profile}
        <div class="profile-header">
            <div class="avatar-large-wrap">
                <UserAvatar userId={profileId ?? ''} name={profile.username} size={120} rounded={false} />
            </div>

            <div class="header-info">
                <div class="header-info-title-row">
                    <h1>{profile.username}</h1>
                </div>

                {#if profile.isAlreadyMyFriend}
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
                {/if}

                <p class="profile-desc-text" style="margin-top: 10px;">{profile.description || ''}</p>

                <div style="margin-top: 15px;">
                    {#if profile.isAlreadyMyFriend}
                        <div class="friend-badge">
                            <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" style="vertical-align: -1px; margin-right: 4px;"><path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>{$t('profile.friends')}
                        </div>
                    {:else if profile.isAlreadyRequested}
                        <button class="btn-disabled" disabled>{$t('profile.friend_request_sent')}</button>
                    {:else}
                        <button class="btn-action" on:click={handleAddFriend}>{$t('profile.add_friend')}</button>
                    {/if}
                </div>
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
                        <a href="/screens/catalog/game/{eg.game.id}" class="activity-card" class:is-playing={profile.isAlreadyMyFriend && eg.playing}>
                            <img src={getBannerUrl(eg.game.bannerMediaId || eg.game.bannerID, eg.game.coverMediaId || eg.game.coverID)} alt={eg.game.title} class="game-img" />
                            <div class="game-info">
                                <div class="game-title">{eg.game.title}</div>
                                <div class="game-stats">
                                    <span class="hours">{formatHours(eg.playtimeMinutes)} {$t('profile.hours_total')}</span>
                                    <span class="last-played">
                                        {#if profile.isAlreadyMyFriend && eg.playing}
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

                {#if profileId}
                    <CommentsSection targetUUID={profileId} />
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

                <div class="section-title">{$t('profile.friends')} <span class="count">{friendsData.length}</span></div>
                <div class="friends-list">
                    {#each friendsData as friend}
                        <div class="friend-item">
                            <UserAvatar userId={friend.friendUUID} size={36} rounded={false} />
                            <div class="friend-details">
                                <a href="/screens/profile/{friend.friendUUID}" class="friend-name" use:userCard={friend.friendUUID}>{$userSummaries[friend.friendUUID]?.name ?? ''}</a>
                            </div>
                        </div>
                    {/each}
                </div>
            </div>
        </div>
    {:else if errorMsg}
        <div class="error-state">
            <p>{errorMsg}</p>
            <button class="btn-action" on:click={() => profileId && loadProfile(profileId)}>{$t('catalog.retry')}</button>
        </div>
    {:else}
        <div class="loading-state">
            <div class="spinner"></div>
        </div>
    {/if}
</div>
</div>
