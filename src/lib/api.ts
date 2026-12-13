import { invoke } from '@tauri-apps/api/core';
import { ACTIVE_SERVER_KEY, DEFAULT_SERVER, normalizeServerUrl } from '#lib/tauri/scope.ts';
import type { CommentResponseDto, GameData, UserOwningGame, UserProfile, GameExecutor } from './types';
import { getAuthorizedMediaUrl } from './media';

/**
 * Friend with name and avatar
 */
export interface Friend {
    id: string;
    username: string;
    name?: string;
    avatar?: string;
    status?: 'in-game' | 'online' | 'away' | 'offline';
}

/**
 * SSO provider for the login page
 */
export interface SsoProviderPublic {
    id: string;
    name: string;
    bannerMediaId: string | null;
}

const usernameCache = new Map<string, string>();

/**
 * Server URL of the session
 * @return string URL
 */
export function getActiveServer(): string {
    return localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER;
}

/**
 * JWT of the session
 * @return string | null Token, null when logged out
 */
export function getAuthToken(): string | null {
    return localStorage.getItem("authToken");
}

/**
 * Logs in with name and password
 * @param serverUrl: string server
 * @param username: string user name
 * @param password: string password
 * @return Promise<any> Login answer
 */
export async function loginUser(serverUrl: string, username: string, password: string): Promise<any> {
    const cleanUrl = normalizeServerUrl(serverUrl);

    const res = await fetch(`${cleanUrl}/api/auth/login`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ username, password })
    });

    if (!res.ok) {
        const errText = await res.text();
        throw new Error(errText || `HTTP Error: ${res.status}`);
    }

    const data = await res.json();
    if (data.token) await storeLogin(cleanUrl, data);
    return data;
}

/**
 * Helper Method: Saves a successful login, password, SSO, quick connect and hands the token to the Rust side
 * @param cleanUrl: string
 * @param data: object
 */
async function storeLogin(cleanUrl: string, data: { token: string; expiresAt: number | string; userId?: string }) {
    localStorage.setItem(ACTIVE_SERVER_KEY, cleanUrl);
    localStorage.setItem("authToken", data.token);
    localStorage.setItem("authExpiry", String(data.expiresAt));
    if (data.userId) {
        localStorage.setItem("userId", data.userId);
    }

    await invoke('set_auth_credentials', {
        serverUrl: cleanUrl,
        jwtToken: data.token
    });
}


/**
 * Quick connect code with its expiry
 */
export interface QuickConnectCode {
    code: string;
    /**
     * Validity of the code from the moment the answer arrived
     */
    expiresInMs: number;
}

/**
 * Waiting client: starts a session. `session` is secret, only this client may know it
 * @param serverUrl: string
 * @param deviceName: string
 * @return Promise<QuickConnectCode & { session: string }>
 */
export async function quickConnectStart(serverUrl: string, deviceName: string): Promise<QuickConnectCode & { session: string }> {
    const cleanUrl = serverUrl.replace(/\/$/, "");
    const res = await fetch(`${cleanUrl}/api/auth/quick/start`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ deviceName })
    });
    if (!res.ok) throw new Error(`HTTP Error: ${res.status}`);
    return res.json();
}

/**
 * Waiting client: current code, or `success`, then the login is stored, or `expired`, start again
 * @param serverUrl: string
 * @param session: string
 * @return Promise<object>
 */
export async function quickConnectPoll(
    serverUrl: string,
    session: string
): Promise<({ status: 'pending' } & QuickConnectCode) | { status: 'success' } | { status: 'expired' }> {
    const cleanUrl = serverUrl.replace(/\/$/, "");
    const res = await fetch(`${cleanUrl}/api/auth/quick/poll`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ session })
    });
    if (!res.ok) throw new Error(`HTTP Error: ${res.status}`);
    const data = await res.json();
    if (data.status === 'success' && data.token) {
        await storeLogin(cleanUrl, data);
        return { status: 'success' };
    }
    return data;
}

/**
 * Result of a quick connect lookup or approve
 */
export type QuickConnectCheck =
    | { ok: true; deviceName: string }
    | { ok: false; error: 'INVALID_CODE' | 'RATE_LIMITED' | 'FAILED' };

/**
 * Helper Method: Calls a quick connect endpoint
 * @param method: 'GET' | 'POST' HTTP method
 * @param action: 'lookup' | 'approve' lookup or approve
 * @param code: string code
 * @return Promise<QuickConnectCheck> Check result
 */
async function quickConnectCall(method: 'GET' | 'POST', action: 'lookup' | 'approve', code: string): Promise<QuickConnectCheck> {
    const res = await fetch(`${getActiveServer()}/api/auth/quick/${action}?code=${encodeURIComponent(code)}`, {
        method,
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
    if (res.ok) {
        const data = await res.json();
        return { ok: true, deviceName: data.deviceName || '' };
    }
    if (res.status === 404) return { ok: false, error: 'INVALID_CODE' };
    if (res.status === 429) return { ok: false, error: 'RATE_LIMITED' };
    return { ok: false, error: 'FAILED' };
}

/**
 * Logged-in client: which device waits behind the code, shown before approving
 * @param code: string
 * @return Promise<QuickConnectCheck>
 */
export function quickConnectLookup(code: string): Promise<QuickConnectCheck> {
    return quickConnectCall('GET', 'lookup', code);
}

/**
 * Logged-in client: log the waiting device in as the current user
 * @param code: string
 * @return Promise<QuickConnectCheck>
 */
export function quickConnectApprove(code: string): Promise<QuickConnectCheck> {
    return quickConnectCall('POST', 'approve', code);
}

/**
 * Whether `username` is already taken on the server, login form: log in vs. register and whether new users may
 * register at all
 * @param serverUrl: string
 * @param username: string
 * @return Promise<object>
 */
export async function checkUsernameExists(serverUrl: string, username: string): Promise<{ exists: boolean; registrationEnabled: boolean }> {
    const cleanUrl = serverUrl.replace(/\/$/, "");
    const res = await fetch(`${cleanUrl}/api/auth/exists?username=${encodeURIComponent(username)}`);
    if (!res.ok) {
        throw new Error(`HTTP Error: ${res.status}`);
    }
    const data = await res.json();
    return { exists: Boolean(data?.exists), registrationEnabled: data?.registrationEnabled !== false };
}

/**
 * Codes the server answers a refused login / registration with, shown translated: `auth.refused.<code>`.
 */
export const REFUSAL_CODES = ['ACCOUNT_LOCKED', 'NO_ROLE', 'REGISTRATION_DISABLED', 'NEW_USERS_DISABLED', 'NO_MAPPED_GROUP'];

/**
 * The refusal code inside an error text, JSON body of a 403, or null
 * @param text: string | null | undefined
 * @return string | null
 */
export function refusalCode(text: string | null | undefined): string | null {
    if (!text) return null;
    try {
        const body = JSON.parse(text);
        if (body && REFUSAL_CODES.includes(body.error)) return body.error;
    } catch { /* not JSON */ }
    return REFUSAL_CODES.find((c) => text.includes(c)) ?? null;
}

/**
 * Registers a new user
 * @param serverUrl: string server
 * @param username: string user name
 * @param password: string password
 * @return Promise<string> Server answer
 */
export async function registerUser(serverUrl: string, username: string, password: string): Promise<string> {
    const cleanUrl = serverUrl.replace(/\/$/, "");

    const res = await fetch(`${cleanUrl}/api/auth/register`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ username, password })
    });

    if (!res.ok) {
        const errText = await res.text();
        throw new Error(errText || `HTTP Error: ${res.status}`);
    }

    return await res.text();
}

/**
 * The game catalog is used by many screens, library, catalog, profile, notifications that are often opened one
 * after another: one request is shared for GAMES_CACHE_MS instead of every screen loading the whole list again
 * Callers get their own copies, so they may change them
 */
const GAMES_CACHE_MS = 30_000;
let gamesCache: { key: string; at: number; request: Promise<GameData[]> } | null = null;

/**
 * All games, cached
 * @param options: { force?: boolean } force to reload
 * @return Promise<GameData[]> Games
 */
export async function fetchAllGames(options: { force?: boolean } = {}): Promise<GameData[]> {
    const key = `${getActiveServer()}|${getAuthToken() ?? ''}`;
    if (options.force || !gamesCache || gamesCache.key !== key || Date.now() - gamesCache.at > GAMES_CACHE_MS) {
        const request = loadAllGames();
        gamesCache = { key, at: Date.now(), request };
        request.catch(() => {
            if (gamesCache?.request === request) gamesCache = null;
        });
    }
    const games = await gamesCache.request;
    return games.map((g) => ({ ...g }));
}

/**
 * Helper Method: Loads all games from the server
 * @return Promise<GameData[]> Games
 */
async function loadAllGames(): Promise<GameData[]> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/gm/games`, {
        method: 'GET',
        headers: {
            'Content-Type': 'application/json',
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) {
        throw new Error(`HTTP Error: ${res.status}`);
    }

    const data: Record<string, Omit<GameData, 'id'>> = await res.json();

    return Object.entries(data).map(([id, gameData]) => ({
        id,
        ...gameData,
        coverMediaId: gameData.coverMediaId || gameData.coverID || null,
        bannerMediaId: gameData.bannerMediaId || gameData.bannerID || null
    }));
}

/**
 * One game
 * @param gameUUID: string game id
 * @return Promise<GameData> Game
 */
export async function fetchGameById(gameUUID: string): Promise<GameData> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/gm/game?gameUUID=${encodeURIComponent(gameUUID)}`, {
        method: 'GET',
        headers: {
            'Content-Type': 'application/json',
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) {
        throw new Error(`HTTP Error: ${res.status}`);
    }

    const data: Record<string, Omit<GameData, 'id'>> = await res.json();
    const gameData = data[gameUUID];

    if (!gameData) {
        throw new Error("Game not found");
    }

    return {
        id: gameUUID,
        ...gameData,
        coverMediaId: gameData.coverMediaId || gameData.coverID || null,
        bannerMediaId: gameData.bannerMediaId || gameData.bannerID || null
    };
}

/**
 * Games the user owns
 * @return Promise<UserOwningGame[]> Owned games
 */
export async function fetchOwnedGames(): Promise<UserOwningGame[]> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/gm/games/owned`, {
        method: 'GET',
        headers: {
            'Content-Type': 'application/json',
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) throw new Error(`HTTP Error: ${res.status}`);
    return await res.json();
}

/**
 * Adds a game to the user
 * @param gameUUID: string game id
 * @return Promise<string> Server answer
 */
export async function buyGame(gameUUID: string): Promise<string> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/gm/game/buy?gameUUID=${encodeURIComponent(gameUUID)}`, {
        method: 'POST',
        headers: {
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) {
        const errText = await res.text();
        throw new Error(errText || `HTTP Error: ${res.status}`);
    }

    return await res.text();
}

/**
 * Comments of an object
 * @param commentableObjectUUID: string game, profile or media
 * @return Promise<CommentResponseDto[]> Comments
 */
export async function fetchComments(commentableObjectUUID: string): Promise<CommentResponseDto[]> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/comment/get?commentableObjectUUID=${encodeURIComponent(commentableObjectUUID)}`, {
        method: 'GET',
        headers: {
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) throw new Error(`HTTP Error: ${res.status}`);
    return await res.json();
}

/**
 * Writes a comment
 * @param commentableObjectUUID: string target
 * @param commentText: string text
 * @return Promise<string> Server answer
 */
export async function postComment(commentableObjectUUID: string, commentText: string): Promise<string> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/comment/write`, {
        method: 'POST',
        headers: {
            'Content-Type': 'application/json',
            'Authorization': token ? `Bearer ${token}` : ''
        },
        body: JSON.stringify({
            commentableObjectUUID: commentableObjectUUID,
            commentText: commentText
        })
    });

    if (!res.ok) {
        const errText = await res.text();
        throw new Error(errText || `HTTP Error: ${res.status}`);
    }

    return await res.text();
}

/**
 * Writes a comment with a picture
 * @param targetUUID: string target
 * @param file: File picture
 * @param commentText: string text
 * @return Promise<CommentResponseDto> New comment
 */
export async function postMediaComment(targetUUID: string, file: File, commentText?: string): Promise<CommentResponseDto> {
    const formData = new FormData();
    formData.append('commentableObjectUUID', targetUUID);
    formData.append('file', file);
    if (commentText && commentText.trim()) {
        formData.append('commentText', commentText.trim());
    }

    const res = await fetch(`${getActiveServer()}/api/comment/write-media`, {
        method: 'POST',
        headers: {
            'Authorization': getAuthToken() ? `Bearer ${getAuthToken()}` : ''
        },
        body: formData
    });
    if (!res.ok) throw new Error(`Failed to post media comment: ${res.status}`);
    return res.json();
}

/**
 * Deletes a comment
 * @param commentUUID: string comment id
 * @return Promise<string> Server answer
 */
export async function deleteComment(commentUUID: string): Promise<string> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/comment/delete?commentUUID=${encodeURIComponent(commentUUID)}`, {
        method: 'DELETE',
        headers: {
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) {
        const errText = await res.text();
        throw new Error(errText || `HTTP Error: ${res.status}`);
    }

    return await res.text();
}

/**
 * Name of a user
 * @param userUUID: any user id
 * @return Promise<string> Name
 */
export async function fetchUsername(userUUID: any): Promise<string> {
    let uuidString = '';
    if (typeof userUUID === 'string') {
        uuidString = userUUID;
    } else if (userUUID && typeof userUUID === 'object') {
        uuidString = userUUID.friendUUID || userUUID.uuid || userUUID.id || '';
    }

    if (!uuidString || typeof uuidString !== 'string') return "Anonymous";
    if (usernameCache.has(uuidString)) return usernameCache.get(uuidString)!;

    const server = getActiveServer();
    const token = getAuthToken();

    try {
        const res = await fetch(`${server}/api/user/name?userUUID=${encodeURIComponent(uuidString)}`, {
            method: 'GET',
            headers: {
                'Authorization': token ? `Bearer ${token}` : ''
            }
        });

        if (!res.ok) {
            return uuidString.substring(0, 8);
        }

        const name = await res.text();
        usernameCache.set(uuidString, name);
        return name;
    } catch (err) {
        console.error("Error loading username:", err);
        return uuidString.substring(0, 8);
    }
}

/**
 * Cover URL
 * @param mediaId: string | null media id
 * @return string URL, empty without media: the card then shows no picture
 */
export function getCoverUrl(mediaId: string | null): string {
    return getAuthorizedMediaUrl(mediaId, '');
}

/**
 * Banner URL, cover as fallback
 * @param bannerMediaId: string | null banner
 * @param coverMediaId: string | null cover
 * @return string URL
 */
export function getBannerUrl(bannerMediaId: string | null, coverMediaId: string | null): string {
    if (bannerMediaId) {
        return getAuthorizedMediaUrl(bannerMediaId, '/login_background.svg');
    }
    if (coverMediaId) {
        return getAuthorizedMediaUrl(coverMediaId, '/login_background.svg');
    }
    return '/login_background.svg';
}

/**
 * Logo URL
 * @param logoMediaId: string | null media id
 * @return string | null URL, null without logo
 */
export function getLogoUrl(logoMediaId: string | null): string | null {
    if (!logoMediaId) return null;
    return getAuthorizedMediaUrl(logoMediaId);
}

/**
 * Own profile
 * @return Promise<UserProfile> Profile
 */
export async function fetchMyProfile(): Promise<UserProfile> {
    const res = await fetch(`${getActiveServer()}/api/profile/me`, {
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
    if (!res.ok) throw new Error("Failed to fetch profile");
    return await res.json();
}

/**
 * Profile of a user
 * @param uuid: string user id
 * @return Promise<UserProfile> Profile
 */
export async function fetchUserProfile(uuid: string): Promise<UserProfile> {
    const res = await fetch(`${getActiveServer()}/api/profile/${uuid}`, {
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
    if (!res.ok) throw new Error("Failed to fetch user profile");
    return await res.json();
}

/**
 * Searches users by name
 * @param searchTerm: string search text
 * @return Promise<string[]> User ids
 */
export async function searchUsers(searchTerm: string): Promise<string[]> {
    if (!searchTerm) return [];
    const res = await fetch(`${getActiveServer()}/api/profile/search/${encodeURIComponent(searchTerm)}`, {
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
    if (!res.ok) return [];
    return await res.json();
}

/**
 * Sends a friend request
 * @param friendUUID: string user id
 */
export async function sendFriendRequest(friendUUID: string): Promise<void> {
    const res = await fetch(`${getActiveServer()}/api/profile/FriendRequest/send?friendUUID=${friendUUID}`, {
        method: 'POST',
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
    if (!res.ok) throw new Error(await res.text() || `HTTP ${res.status}`);
}

/**
 * Accepts or declines a request
 * @param friendUUID: string user id
 * @param status: 'accept' | 'decline' new state
 */
export async function handleFriendRequest(friendUUID: string, status: 'accept' | 'decline'): Promise<void> {
    const res = await fetch(`${getActiveServer()}/api/profile/FriendRequest/${status}?friendUUID=${friendUUID}`, {
        method: 'POST',
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
    if (!res.ok) throw new Error(await res.text() || `HTTP ${res.status}`);
}

/**
 * Friends and pending requests of the current user, ids only, names / pictures via `#lib/users.ts`.
 */
export interface FriendState {
    friendIds: string[];
    incomingIds: string[];
    outgoingIds: string[];
}

/**
 * Friends and open requests
 * @return Promise<FriendState> Friend state
 */
export async function fetchFriendState(): Promise<FriendState> {
    const profile: any = await fetchMyProfile();
    return {
        friendIds: (profile.friends || []).map((f: any) => (typeof f === 'string' ? f : f.friendUUID || f.uuid || f.id)),
        incomingIds: profile.incomingFriendRequests || [],
        outgoingIds: profile.outgoingFriendRequests || []
    };
}

/**
 * Removes a friend
 * @param friendUUID: string user id
 */
export async function removeFriend(friendUUID: string): Promise<void> {
    await fetch(`${getActiveServer()}/api/profile/friend/remove?friendsUUID=${friendUUID}`, {
        method: 'POST',
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
}

/**
 * Changes name or password
 * @param field: 'username' | 'password' | 'description' field
 * @param value: string new value
 */
export async function editProfile(field: 'username' | 'password' | 'description', value: string): Promise<void> {
    const res = await fetch(`${getActiveServer()}/api/profile/me/edit/${field}?value=${encodeURIComponent(value)}`, {
        method: 'POST',
        headers: { 'Authorization': `Bearer ${getAuthToken()}` }
    });
    if (!res.ok) {
        throw new Error((await res.text().catch(() => '')) || `HTTP Error: ${res.status}`);
    }
}

/**
 * Id of the logged in user
 * @return Promise<string> User id
 */
export async function fetchCurrentUserId(): Promise<string> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/auth/currentID`, {
        method: 'GET',
        headers: {
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) {
        throw new Error(`HTTP Error: ${res.status}`);
    }

    const text = await res.text();
    return text.replace(/['"]/g, '');
}

/**
 * Friends with names
 * @return Promise<Friend[]> Friends
 */
export async function fetchFriends(): Promise<Friend[]> {
    try {
        const profile = await fetchMyProfile();
        const rawFriends = profile.friends || [];

        const friendsList: Friend[] = await Promise.all(
            rawFriends.map(async (f: any) => {
                const friendUUID = typeof f === 'string' ? f : (f.friendUUID || f.uuid || f.id);
                const username = await fetchUsername(friendUUID);

                return {
                    id: friendUUID,
                    username: username,
                    name: username,
                    status: 'online'
                };
            })
        );

        return friendsList;
    } catch (err) {
        console.error("Error fetching friends:", err);
        return [];
    }
}

/**
 * Uploads a profile picture
 * @param file: File picture
 * @return Promise<string> Media id
 */
export async function uploadProfilePicture(file: File): Promise<string> {
    const formData = new FormData();
    formData.append('file', file);

    const token = localStorage.getItem('authToken');
    const response = await fetch(`${getActiveServer()}/api/user/profile-picture`, {
        method: 'POST',
        headers: {
            'Authorization': `Bearer ${token}`
        },
        body: formData
    });

    if (!response.ok) {
        const errorText = await response.text();
        throw new Error(errorText || 'Failed to upload profile picture');
    }

    const data = await response.json();
    return data.profilePictureId;
}

/**
 * Removes the profile picture
 */
export async function deleteProfilePicture(): Promise<void> {
    const token = localStorage.getItem('authToken');
    const response = await fetch(`${getActiveServer()}/api/user/profile-picture`, {
        method: 'DELETE',
        headers: {
            'Authorization': `Bearer ${token}`
        }
    });

    if (!response.ok) {
        const errorText = await response.text();
        throw new Error(errorText || 'Failed to delete profile picture');
    }
}

/**
 * Fetch with JWT, JSON parsed
 * @param endpoint: string path below /api
 * @param options: RequestInit fetch options
 * @return Promise<T> Parsed answer
 */
export async function apiFetch<T>(endpoint: string, options: RequestInit = {}): Promise<T> {
    const server = getActiveServer();
    const token = getAuthToken();

    const headers: Record<string, string> = {
        'Content-Type': 'application/json',
        ...(token ? { 'Authorization': `Bearer ${token}` } : {}),
        ...(options.headers as Record<string, string> || {})
    };

    const response = await fetch(`${server}${endpoint}`, {
        ...options,
        headers
    });

    if (!response.ok) {
        const errText = await response.text();
        throw new Error(errText || `HTTP Error: ${response.status}`);
    }

    return await response.json();
}

/**
 * All executors of the server
 * @return Promise<Record<string, GameExecutor>> Map id to executor
 */
export async function fetchAllExecutors(): Promise<Record<string, GameExecutor>> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/gm/executors`, {
        method: 'GET',
        headers: {
            'Content-Type': 'application/json',
            'Authorization': token ? `Bearer ${token}` : ''
        }
    });

    if (!res.ok) {
        return {};
    }

    return await res.json();
}

/**
 * Builds the public URL for streaming an SSO provider banner image
 * @param serverUrl: string
 * @param bannerMediaId: string
 * @return string
 */
export function getSsoBannerUrl(serverUrl: string, bannerMediaId: string): string {
    const cleanUrl = serverUrl.replace(/\/$/, "");
    return `${cleanUrl}/api/sso/banner/${bannerMediaId}`;
}

/**
 * Fetches all enabled public SSO providers from the specified Fream server
 * @param serverUrl: string
 * @return Promise<SsoProviderPublic[]>
 */
export async function fetchPublicSsoProviders(serverUrl: string): Promise<SsoProviderPublic[]> {
    const cleanUrl = serverUrl.replace(/\/$/, "");
    try {
        const res = await fetch(`${cleanUrl}/api/sso/providers/public`, {
            method: "GET"
        });
        if (!res.ok) return [];
        return await res.json();
    } catch (err) {
        console.error("Failed to fetch public SSO providers:", err);
        return [];
    }
}

/**
 * Requests the OpenID Connect authorization redirect URL for a provider
 * @param serverUrl: string
 * @param providerId: string
 * @param redirectUri: string
 * @param state: string
 * @return Promise<object>
 */
export async function getSsoAuthorizationUrl(
    serverUrl: string,
    providerId: string,
    redirectUri: string,
    state: string
): Promise<{ authorizationUrl: string; state: string }> {
    const cleanUrl = serverUrl.replace(/\/$/, "");
    const params = new URLSearchParams({ redirectUri, state });

    const res = await fetch(`${cleanUrl}/api/sso/authorize/${providerId}?${params.toString()}`, {
        method: "GET"
    });

    if (!res.ok) {
        const errText = await res.text();
        throw new Error(errText || `HTTP Error: ${res.status}`);
    }

    return await res.json();
}

/**
 * Polls the Fream backend to check if the external browser SSO login has completed
 * @param serverUrl: string
 * @param state: string
 * @return Promise<object>
 */
export async function pollSsoClientLogin(
    serverUrl: string,
    state: string
): Promise<{ status: 'pending' | 'success' | 'error'; error?: string }> {
    const cleanUrl = serverUrl.replace(/\/$/, "");
    const params = new URLSearchParams({ state });

    const res = await fetch(`${cleanUrl}/api/sso/client-poll?${params.toString()}`, {
        method: "GET"
    });

    if (!res.ok) {
        throw new Error(`HTTP Error: ${res.status}`);
    }

    const data = await res.json();

    if (data.status === "success" && data.token) {
        await storeLogin(cleanUrl, data);
    }

    return data;
}

/**
 * Opens an external URL in the user's default system browser via Tauri
 * @param url: string
 */
export async function openExternalBrowser(url: string): Promise<void> {
    try {
        await invoke('open_external_url', { url });
    } catch {
        // Fallback if running in plain browser outside Tauri
        window.open(url, '_blank');
    }
}