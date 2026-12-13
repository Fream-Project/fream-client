/**
 * Game invites through Fream, an emulator speaking the game bridge protocol, see src-tauri/src/multiplayer/game_bridge.rs
 *
 * Inviting: the game opens /screens/game-invite or invites a player from its own list with `fream://game-invite-sent`
 * both send a chat message with a game invite
 * Accepting, "Join game" in the chat: join the Multiplayer lobby, connect its LAN, then the game joins the
 * inviter's session, its join token, a game that is not running is started and joins once its emulator is ready
 */
import { invoke } from '@tauri-apps/api/core';
import { fetchAllGames, fetchOwnedGames, fetchUsername } from '#lib/api.ts';
import { createChat, fetchUserChats, sendMessage } from '#lib/api/messaging.ts';
import {
    buildGameInviteText,
    connectToVirtualLan,
    fetchNetworkMembers,
    fetchUserNetworks,
    freamNumericId,
    gameBridgeJoin,
    getMultiplayerStatus,
    joinNetwork,
    type GameBridgeEvent,
    type GameInvitePayload
} from '#lib/api/multiplayer.ts';
import { askInThisWindow, launchWithSaveDecisions } from '#lib/saveConflicts.ts';

/**
 * i18n key, `game_invite.*` describing what happened
 */
export type JoinOutcome = 'join_sent' | 'join_waits' | 'not_owned';

/**
 * Sends a game invite as chat message to one user
 */
export async function sendGameInvite(me: string, userId: string, invite: GameInvitePayload): Promise<void> {
    const chats = await fetchUserChats();
    const direct = chats.find((c) => c.chattersIds.length === 2 && c.chattersIds.includes(userId) && c.chattersIds.includes(me));
    const chatId = direct ? direct.id : await createChat([userId]);
    await sendMessage(chatId, buildGameInviteText(invite), null);
}

/**
 * Accepts a game invite, see the module comment
 */
export async function acceptGameInvite(me: string, invite: GameInvitePayload): Promise<JoinOutcome> {
    if (invite.networkId) {
        try {
            await joinNetwork(invite.networkId);
        } catch {
            // already a member
        }
        // The game finds the inviter over the lobby's LAN, not fatal: players on the same network or computer
        // find each other without it
        try {
            const status = await getMultiplayerStatus();
            if (status.activeNetworkId !== invite.networkId) {
                const members = await fetchNetworkMembers(invite.networkId);
                const mine = members.find((m) => m.userId === me);
                if (mine) {
                    await connectToVirtualLan(invite.networkId, me, mine.virtualIpAddress, mine.virtualMacAddress, members);
                }
            }
        } catch (e) {
            console.warn('[GameInvite] could not connect the lobby LAN:', e);
        }
    }

    const from = freamNumericId(invite.hostUserId);
    const running = await invoke<string[]>('running_games');
    if (running.includes(invite.gameId)) {
        await gameBridgeJoin(invite.gameId, invite.joinToken, from);
        return 'join_sent';
    }

    const owned = await fetchOwnedGames();
    const ownership = owned.find((o) => o.gameUUID === invite.gameId);
    if (!ownership) return 'not_owned';
    // Queued until the game's emulator connects
    await gameBridgeJoin(invite.gameId, invite.joinToken, from);
    const games = await fetchAllGames().catch(() => []);
    const title = games.find((g) => g.id === invite.gameId)?.title ?? '';
    await launchWithSaveDecisions(invite.gameId, ownership.owningGameUUID, localStorage.getItem('authToken') || '',
        askInThisWindow(title));
    return 'join_waits';
}

/**
 * The game invited a player from its own friend list, `fream://game-invite-sent`: send the chat invite to the
 * Fream user with that numeric id, a member of one of our lobbies, runs in the main window only
 */
export async function forwardGameInvite(me: string, event: GameBridgeEvent): Promise<boolean> {
    const networks = await fetchUserNetworks();
    const status = await getMultiplayerStatus().catch(() => null);
    // The connected lobby first: its members are the ones playing together right now
    const ordered = [...networks].sort((a, b) => Number(b.id === status?.activeNetworkId) - Number(a.id === status?.activeNetworkId));
    for (const network of ordered) {
        const members = await fetchNetworkMembers(network.id).catch(() => []);
        const target = members.find((m) => m.userId !== me && freamNumericId(m.userId) === event.peer);
        if (!target) continue;
        const games = await fetchAllGames().catch(() => []);
        await sendGameInvite(me, target.userId, {
            networkId: network.id,
            lobbyName: network.name,
            gameId: event.gameId,
            gameTitle: games.find((g) => g.id === event.gameId)?.title ?? '',
            joinToken: event.joinToken,
            hostUserId: me
        });
        console.info(`[GameInvite] game invited ${event.peer}: chat invite sent to ${await fetchUsername(target.userId).catch(() => target.userId)}`);
        return true;
    }
    console.warn(`[GameInvite] game invited ${event.peer}, who is in none of our lobbies`);
    return false;
}

/**
 * Query of the invite window for a game's invite request
 */
export function inviteWindowUrl(event: Pick<GameBridgeEvent, 'gameId' | 'joinToken'>): string {
    const q = new URLSearchParams({ game: event.gameId, token: event.joinToken || '' });
    return `/screens/game-invite?${q}`;
}
