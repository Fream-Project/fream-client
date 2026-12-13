<script lang="ts">
    /**
     * Invite window of a running game, the game asked for its invite dialog, see `multiplayer::game_bridge`:
     * lists the members of the Multiplayer lobby, an invite is a chat message they join from, Chat.svelte
     * Shown inside the in-game overlay or, without overlay, as a small window of the client
     */
    import { onMount } from 'svelte';
    import { page } from '$app/state';
    import { t } from 'svelte-i18n';
    import { getCurrentWindow } from '@tauri-apps/api/window';
    import '#lib/styles/multiplayer.css';
    import { fetchAllGames, fetchCurrentUserId, fetchUsername } from '#lib/api.ts';
    import { sendGameInvite } from '#lib/gameInvites.ts';
    import {
        fetchNetworkMembers,
        fetchUserNetworks,
        gameBridgeState,
        getMultiplayerStatus,
        type MultiplayerStatus,
        type NetworkMember,
        type VirtualNetwork
    } from '#lib/api/multiplayer.ts';
    import { isInOverlay } from '#lib/overlaySettings.ts';

    type InviteState = 'idle' | 'sending' | 'sent' | 'failed';

    const gameId = page.url.searchParams.get('game') ?? '';
    let joinToken = $state(page.url.searchParams.get('token') ?? '');

    let loading = $state(true);
    let error = $state('');
    let me = $state('');
    let gameTitle = $state('');
    let networks = $state<VirtualNetwork[]>([]);
    let networkId = $state('');
    let members = $state<NetworkMember[]>([]);
    let names = $state<Record<string, string>>({});
    let status = $state<MultiplayerStatus | null>(null);
    let invites = $state<Record<string, InviteState>>({});

    const inOverlay = isInOverlay();
    const others = $derived(members.filter((m) => m.userId !== me));
    /**
     * Virtual IP of a member
     * @param userId: string user id
     * @return IP, undefined if none
     */
    const lanOf = (userId: string) =>
        status?.activeNetworkId === networkId ? status.peers.find((p) => p.userId === userId) : undefined;
    const canInvite = $derived(!!gameId && !!joinToken);

    /**
     * Loads the lobby members
     */
    async function loadMembers() {
        members = [];
        if (!networkId) return;
        try {
            members = await fetchNetworkMembers(networkId);
            for (const m of members) {
                if (!names[m.userId]) {
                    void fetchUsername(m.userId)
                        .then((n) => (names = { ...names, [m.userId]: n }))
                        .catch(() => {});
                }
            }
        } catch (e) {
            error = String(e);
        }
    }

    /**
     * Invites a member
     * @param userId: string user id
     */
    async function invite(userId: string) {
        if (!canInvite || invites[userId] === 'sending') return;
        invites = { ...invites, [userId]: 'sending' };
        try {
            const network = networks.find((n) => n.id === networkId);
            await sendGameInvite(me, userId, {
                networkId,
                lobbyName: network?.name ?? '',
                gameId,
                gameTitle,
                joinToken,
                hostUserId: me
            });
            invites = { ...invites, [userId]: 'sent' };
        } catch (e) {
            console.error('[GameInvite] invite failed:', e);
            invites = { ...invites, [userId]: 'failed' };
        }
    }

    /**
     * Closes the window
     */
    async function close() {
        if (isInOverlay()) {
            window.top?.postMessage({ type: 'fream-overlay-close', panel: 'invite' }, window.location.origin);
        } else {
            await getCurrentWindow().close();
        }
    }

    onMount(async () => {
        try {
            me = localStorage.getItem('userId') || (await fetchCurrentUserId());
            const [nets, mp, games] = await Promise.all([
                fetchUserNetworks(),
                getMultiplayerStatus().catch(() => null),
                fetchAllGames().catch(() => [])
            ]);
            networks = nets;
            status = mp;
            gameTitle = games.find((g) => g.id === gameId)?.title ?? '';
            networkId = mp?.activeNetworkId && nets.some((n) => n.id === mp.activeNetworkId) ? mp.activeNetworkId : (nets[0]?.id ?? '');
            // The dialog was opened without a session: the one the game is in now
            if (!joinToken && gameId) {
                const state = await gameBridgeState(gameId).catch(() => null);
                if (state?.joinToken) joinToken = state.joinToken;
            }
            await loadMembers();
        } catch (e) {
            error = String(e);
        } finally {
            loading = false;
        }
    });
</script>

<div class="gi">
    <header class="gi-head">
        <div>
            {#if !inOverlay}<h2>{$t('game_invite.title')}</h2>{/if}
            {#if gameTitle}<div class="gi-game">{gameTitle}</div>{/if}
        </div>
        {#if !inOverlay}
            <button type="button" class="mp-btn-primary gi-close" onclick={close}>{$t('common.close')}</button>
        {/if}
    </header>

    {#if loading}
        <p class="gi-note">{$t('game_invite.loading')}</p>
    {:else if error}
        <p class="gi-note gi-error">{$t('game_invite.load_failed')}</p>
    {:else if networks.length === 0}
        <p class="gi-note">{$t('game_invite.no_lobby')}</p>
    {:else}
        {#if networks.length > 1}
            <label class="gi-lobby">
                <span>{$t('game_invite.lobby')}</span>
                <select bind:value={networkId} onchange={loadMembers}>
                    {#each networks as n (n.id)}
                        <option value={n.id}>{n.name}</option>
                    {/each}
                </select>
            </label>
        {/if}
        {#if !canInvite}
            <p class="gi-note">{$t('game_invite.no_game_lobby')}</p>
        {/if}
        {#if others.length === 0}
            <p class="gi-note">{$t('game_invite.no_members')}</p>
        {:else}
            <ul class="gi-list">
                {#each others as m (m.userId)}
                    {@const lan = lanOf(m.userId)}
                    {@const state = invites[m.userId] ?? 'idle'}
                    <li class="gi-row">
                        <div class="gi-who">
                            <span class="gi-name">{names[m.userId] ?? m.virtualIpAddress}</span>
                            <span class="gi-status" class:on={lan?.online}>
                                {lan?.online ? $t('game_invite.in_lan') : $t('game_invite.not_in_lan')}
                            </span>
                        </div>
                        <button
                                type="button"
                                class="mp-btn-primary"
                                disabled={!canInvite || state === 'sending' || state === 'sent'}
                                onclick={() => invite(m.userId)}
                        >
                            {state === 'sent'
                                ? $t('game_invite.sent')
                                : state === 'sending'
                                  ? $t('game_invite.sending')
                                  : state === 'failed'
                                    ? $t('game_invite.retry')
                                    : $t('game_invite.invite')}
                        </button>
                    </li>
                {/each}
            </ul>
        {/if}
        <p class="gi-hint">{$t('game_invite.hint')}</p>
    {/if}
</div>

<style>
    .gi {
        box-sizing: border-box;
        min-height: 100vh;
        padding: 18px 20px;
        background: #12141b;
        color: #e2e8f0;
        font-size: 13px;
    }
    .gi-head {
        display: flex;
        justify-content: space-between;
        align-items: flex-start;
        gap: 12px;
        margin-bottom: 14px;
    }
    h2 {
        margin: 0;
        font-size: 17px;
        color: #f1f5f9;
    }
    .gi-game {
        margin-top: 3px;
        color: #94a3b8;
    }
    .gi-close {
        background: rgba(255, 255, 255, 0.08);
    }
    .gi-lobby {
        display: flex;
        align-items: center;
        gap: 10px;
        margin-bottom: 12px;
        color: #94a3b8;
    }
    .gi-lobby select {
        flex: 1;
        background: #181b23;
        color: #e2e8f0;
        border: 1px solid rgba(255, 255, 255, 0.15);
        border-radius: 5px;
        padding: 6px 8px;
    }
    .gi-list {
        list-style: none;
        margin: 0;
        padding: 0;
        display: flex;
        flex-direction: column;
        gap: 6px;
    }
    .gi-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 9px 12px;
        background: #181b23;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 6px;
    }
    .gi-who {
        display: flex;
        flex-direction: column;
        min-width: 0;
    }
    .gi-name {
        font-weight: 600;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .gi-status {
        font-size: 11px;
        color: #64748b;
    }
    .gi-status.on {
        color: #34d399;
    }
    .gi-note {
        color: #94a3b8;
    }
    .gi-error {
        color: #fca5a5;
    }
    .gi-hint {
        margin-top: 14px;
        font-size: 11px;
        color: #64748b;
    }
</style>
