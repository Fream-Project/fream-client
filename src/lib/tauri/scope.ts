import { browser } from '$app/env';
import { invoke } from '@tauri-apps/api/core';

/**
 * Identifies one local library: a user on a server inside a storage root
 * Every Rust command that touches the library takes exactly these three
 */
export interface LibraryScope {
    // Index signature so a scope can be passed straight to `invoke`.
    [key: string]: string;
    basePath: string;
    serverUrl: string;
    userId: string;
}

export const STORAGE_PATH_KEY = 'libraryStoragePath';
export const ACTIVE_SERVER_KEY = 'activeServer';
export const USER_ID_KEY = 'userId';

export const DEFAULT_SERVER = 'http://localhost:8080';

/**
 * A server address as the user typed or pasted it, in the form it is stored under ACTIVE_SERVER_KEY: no surrounding
 * whitespace, no trailing slashes, every write of the key goes through this, fetch and reqwest ignore surrounding
 * spaces, the signaling WebSocket does not (a pasted " https://" made every lobby peer unreachable)
 */
export function normalizeServerUrl(url: string): string {
    return url.trim().replace(/\/+$/, '');
}

/**
 * Current library scope
 * @return LibraryScope Scope
 */
export function getScope(): LibraryScope {
    if (!browser) return { basePath: '', serverUrl: DEFAULT_SERVER, userId: '' };
    return {
        basePath: localStorage.getItem(STORAGE_PATH_KEY) ?? '',
        serverUrl: localStorage.getItem(ACTIVE_SERVER_KEY) ?? DEFAULT_SERVER,
        userId: localStorage.getItem(USER_ID_KEY) ?? ''
    };
}

/**
 * A scope is only usable once a storage folder was picked and the user is known
 */
export function isScopeReady(scope: LibraryScope = getScope()): boolean {
    return Boolean(scope.basePath && scope.serverUrl && scope.userId);
}

/**
 * Tells Rust the storage folder: the client keeps its own files, logs in `<storage>/Client/` there
 * Called at start and whenever the folder changes
 */
export function reportStorageRoot() {
    if (!browser) return;
    invoke('set_client_storage_root', { basePath: localStorage.getItem(STORAGE_PATH_KEY) ?? '' }).catch(() => {});
}
