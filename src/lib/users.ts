import { writable, get } from 'svelte/store';
import { getActiveServer, getAuthToken, fetchUsername } from '#lib/api.ts';
import { getAuthorizedMediaUrl } from '#lib/media.ts';

/**
 * What lists, chats and comments show of a user
 */
export interface UserSummary {
    id: string;
    name: string;
    /**
     * Profile picture, null when the user has none
     */
    avatarUrl: string | null;
    /**
     * Frame drawn around the profile picture, null when the user has none
     */
    frameUrl: string | null;
}

/**
 * A stored profile medium, frame / background with its type: videos and images render differently
 */
export interface ProfileMediaRef {
    id: string;
    mimeType: string;
}

/**
 * Media reference -> what `ProfileMediaView` renders
 */
export function profileMediaSource(ref: ProfileMediaRef | null | undefined): { url: string; mimeType: string } | null {
    return ref?.id ? { url: getAuthorizedMediaUrl(ref.id), mimeType: ref.mimeType || '' } : null;
}

/**
 * Shared cache: every component that shows a user reads from here, so each user is fetched once per window
 */
export const userSummaries = writable<Record<string, UserSummary>>({});

const inflight = new Map<string, Promise<UserSummary>>();

/**
 * Helper Method: Summary when loading fails
 * @param id: string user id
 * @return UserSummary Summary with the id as name
 */
function fallback(id: string): UserSummary {
    return { id, name: id.substring(0, 8), avatarUrl: null, frameUrl: null };
}

/**
 * Name only, through the older name endpoint, backend without `/api/user/summary`.
 */
async function fetchNameOnly(id: string): Promise<UserSummary> {
    return { id, name: await fetchUsername(id), avatarUrl: null, frameUrl: null };
}

/**
 * Helper Method: Loads a user summary
 * @param id: string user id
 * @return Promise<UserSummary> Summary
 */
async function fetchSummary(id: string): Promise<UserSummary> {
    const res = await fetch(`${getActiveServer()}/api/user/summary?userUUID=${encodeURIComponent(id)}`, {
        headers: { Authorization: `Bearer ${getAuthToken() ?? ''}` }
    });
    if (!res.ok) {
        console.warn(`User summary of ${id} not available (HTTP ${res.status}), using the name endpoint`);
        return fetchNameOnly(id);
    }
    const data = await res.json();
    const pictureId: string | null = data.profilePictureId || null;
    const frameId: string | null = data.profileFrameId || null;
    return {
        id,
        name: data.username || id.substring(0, 8),
        avatarUrl: pictureId ? getAuthorizedMediaUrl(pictureId) : null,
        frameUrl: frameId ? getAuthorizedMediaUrl(frameId) : null
    };
}

/**
 * Name and profile picture of `id`, cached, parallel calls share one request
 */
export function resolveUser(id: string): Promise<UserSummary> {
    if (!id) return Promise.resolve(fallback(''));
    const cached = get(userSummaries)[id];
    if (cached) return Promise.resolve(cached);
    const pending = inflight.get(id);
    if (pending) return pending;

    const request = fetchSummary(id)
        .catch((e) => {
            console.warn('Could not load user', id, e);
            return fetchNameOnly(id).catch(() => fallback(id));
        })
        .then((summary) => {
            userSummaries.update((all) => ({ ...all, [id]: summary }));
            inflight.delete(id);
            return summary;
        });
    inflight.set(id, request);
    return request;
}

/**
 * Summaries of users, cached
 * @param ids: Iterable<string> user ids
 * @return Promise<UserSummary[]> Summaries
 */
export function resolveUsers(ids: Iterable<string>): Promise<UserSummary[]> {
    return Promise.all([...new Set(ids)].filter(Boolean).map(resolveUser));
}

/**
 * Forget a user, e.g. after they changed their picture or name, the next `resolveUser` loads it again
 */
export function invalidateUser(id: string) {
    userSummaries.update((all) => {
        const { [id]: _removed, ...rest } = all;
        return rest;
    });
}


/**
 * Data of a user card
 */
export interface UserCard {
    id: string;
    name: string;
    online: boolean;
    isFriend: boolean;
    isSelf: boolean;
    /**
     * Only for friends, and oneself, null when not playing
     */
    playingGameTitle: string | null;
    cardBackground: ProfileMediaRef | null;
}

const CARD_TTL_MS = 30_000;
const cardCache = new Map<string, { at: number; card: Promise<UserCard> }>();

/**
 * Data of the hover card, cached 30 s: online state and game change
 */
export function fetchUserCard(id: string): Promise<UserCard> {
    const hit = cardCache.get(id);
    if (hit && Date.now() - hit.at < CARD_TTL_MS) return hit.card;
    const card = (async () => {
        const res = await fetch(`${getActiveServer()}/api/user/card?userUUID=${encodeURIComponent(id)}`, {
            headers: { Authorization: `Bearer ${getAuthToken() ?? ''}` }
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const d = await res.json();
        // The card also brings the current picture / frame: keep the shared cache in step
        userSummaries.update((all) => ({
            ...all,
            [id]: {
                id,
                name: d.username || id.substring(0, 8),
                avatarUrl: d.profilePictureId ? getAuthorizedMediaUrl(d.profilePictureId) : null,
                frameUrl: d.profileFrameId ? getAuthorizedMediaUrl(d.profileFrameId) : null
            }
        }));
        return {
            id,
            name: d.username || id.substring(0, 8),
            online: !!d.online,
            isFriend: !!d.isFriend,
            isSelf: !!d.isSelf,
            playingGameTitle: d.playingGameTitle ?? null,
            cardBackground: d.cardBackground ?? null
        };
    })();
    cardCache.set(id, { at: Date.now(), card });
    card.catch(() => cardCache.delete(id));
    return card;
}

/**
 * Forget the cached card, after editing one's own profile
 */
export function invalidateUserCard(id: string) {
    cardCache.delete(id);
}


export type ProfileMediaSlot = 'picture' | 'frame' | 'background' | 'card-background';

/**
 * Size limits of profile media
 */
export interface ProfileMediaLimits {
    maxSizeMb: number;
    /**
     * Accepted MIME types per slot
     */
    formats: Record<ProfileMediaSlot, string[]>;
}

/**
 * Profile media limits
 * @return Promise<ProfileMediaLimits> Limits
 */
export async function fetchProfileMediaLimits(): Promise<ProfileMediaLimits> {
    const res = await fetch(`${getActiveServer()}/api/user/profile-media/limits`, {
        headers: { Authorization: `Bearer ${getAuthToken() ?? ''}` }
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.json();
}

/**
 * Upload error the edit page shows: FILE_TOO_LARGE, UNSUPPORTED_FORMAT, EMPTY_FILE or UPLOAD_FAILED
 */
export class ProfileMediaUploadError extends Error {
    constructor(public code: string, message: string, public maxSizeMb?: number) {
        super(message);
    }
}

/**
 * Uploads a profile picture or frame
 * @param slot: ProfileMediaSlot slot
 * @param file: File file
 * @return Promise<ProfileMediaRef> Stored media
 */
export async function uploadProfileMedia(slot: ProfileMediaSlot, file: File): Promise<ProfileMediaRef> {
    const form = new FormData();
    form.append('file', file);
    const res = await fetch(`${getActiveServer()}/api/user/profile-media/${slot}`, {
        method: 'POST',
        headers: { Authorization: `Bearer ${getAuthToken() ?? ''}` },
        body: form
    });
    if (!res.ok) {
        let data: any = {};
        try { data = await res.json(); } catch { /* not JSON (e.g. proxy limit) */ }
        throw new ProfileMediaUploadError(
            data.error || (res.status === 413 ? 'FILE_TOO_LARGE' : 'UPLOAD_FAILED'),
            data.message || `HTTP ${res.status}`,
            data.maxSizeMb
        );
    }
    const data = await res.json();
    return { id: data.mediaId, mimeType: data.mimeType };
}

/**
 * Removes profile media
 * @param slot: ProfileMediaSlot slot
 */
export async function deleteProfileMedia(slot: ProfileMediaSlot): Promise<void> {
    const res = await fetch(`${getActiveServer()}/api/user/profile-media/${slot}`, {
        method: 'DELETE',
        headers: { Authorization: `Bearer ${getAuthToken() ?? ''}` }
    });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
}
