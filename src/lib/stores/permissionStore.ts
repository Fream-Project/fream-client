import { writable, derived, get } from 'svelte/store';
import { getActiveServer, getAuthToken } from '#lib/api.ts';

/**
 * What the logged-in user may do, GET /api/user/permissions, the client hides what he may not, the server checks
 * everything anyway, until the first answer everything counts as allowed, no flicker, the server decides
 */
export interface MyPermissions {
    loaded: boolean;
    admin: boolean;
    permissions: Set<string>;
    limits: Record<string, number>;
}

const initial: MyPermissions = { loaded: false, admin: false, permissions: new Set(), limits: {} };

export const myPermissions = writable<MyPermissions>(initial);

/**
 * `$can('game.download')`
 */
export const can = derived(myPermissions, (p) => (permission: string): boolean =>
    !p.loaded || p.admin || p.permissions.has(permission));

/**
 * Limit of the user, -1 = unlimited, undefined while unknown
 */
export function limitOf(key: string): number | undefined {
    const p = get(myPermissions);
    return p.loaded ? p.limits[key] : undefined;
}

/**
 * Reason the server gave for refusing the account, ACCOUNT_LOCKED / NO_ROLE, shown on the login screen
 */
export const ACCOUNT_REFUSED_KEY = 'accountRefused';

export type RefreshResult = 'ok' | 'refused' | 'unavailable';

/**
 * Reloads the permissions of the user
 * @return Promise<RefreshResult> Result
 */
export async function refreshPermissions(): Promise<RefreshResult> {
    const token = getAuthToken();
    if (!token) {
        myPermissions.set(initial);
        return 'unavailable';
    }
    try {
        const res = await fetch(`${getActiveServer().replace(/\/$/, '')}/api/user/permissions`, {
            headers: { Authorization: `Bearer ${token}` }
        });
        if (res.status === 403) {
            const body = await res.json().catch(() => ({}));
            if (body?.error === 'ACCOUNT_LOCKED' || body?.error === 'NO_ROLE') {
                sessionStorage.setItem(ACCOUNT_REFUSED_KEY, body.error);
                myPermissions.set(initial);
                return 'refused';
            }
        }
        if (!res.ok) return 'unavailable';
        const data = await res.json();
        myPermissions.set({
            loaded: true,
            admin: Boolean(data.admin),
            permissions: new Set<string>(data.permissions ?? []),
            limits: data.limits ?? {}
        });
        return 'ok';
    } catch {
        return 'unavailable';
    }
}

/**
 * Forgets the permissions
 */
export function clearPermissions(): void {
    myPermissions.set(initial);
}
