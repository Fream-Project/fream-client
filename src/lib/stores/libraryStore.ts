import { writable, get } from 'svelte/store';
import { browser } from '$app/env';
import { listen } from '@tauri-apps/api/event';
import { getScope, isScopeReady } from '#lib/tauri/scope.ts';
import {
    listExecutors,
    listGameConfigs,
    listRuntimes,
    runningGames,
    verifyLibrary,
    startRemotePlayHost,
    beginRemotePlayStream,
    stopRemotePlaySession
} from '#lib/tauri/library.ts';
import { downloadStore } from '#lib/stores/downloadStore.ts';
import { cachedOwnedGamesList, cachedSidebarAvailableGenres } from '#lib/stores/libraryFilterStore.ts';
import { fetchAllGames, fetchOwnedGames } from '#lib/api.ts';
import {
    startDevicePresenceLoop,
    updateLocalDeviceState,
    onRemoteDeviceCommand,
    ensureLocalDevice,
    type RemoteDeviceCommand
} from '#lib/api/devices.ts';
import { askRemoteViewer, installRemoteSaveConflictHandlers, launchWithSaveDecisions } from '#lib/saveConflicts.ts';
import type { GameConfig, GameExecutor, RuntimeConfig } from '#lib/types.ts';

const games = writable<Record<string, GameConfig>>({});
const runtimes = writable<Record<string, RuntimeConfig>>({});
const executors = writable<Record<string, GameExecutor>>({});
const running = writable<string[]>([]);

export const installedGames = { subscribe: games.subscribe };
export const installedRuntimes = { subscribe: runtimes.subscribe };
export const localExecutors = { subscribe: executors.subscribe };
export const runningGameIds = { subscribe: running.subscribe };
/**
 * Remote Play this device is hosting right now, another device watches the game
 */
const hosted = writable<{ gameId: string; sessionId: string } | null>(null);
export const hostedRemotePlay = { subscribe: hosted.subscribe };

/**
 * Helper Method: Sends installed and running games with the heartbeat
 */
function syncPresenceFromStores() {
    if (!browser) return;
    const gameMap = get(games);
    const installedIds = Object.entries(gameMap)
        .filter(([, cfg]) => Boolean(cfg?.installed))
        .map(([id]) => id);

    const runningList = get(running);
    const activeDlMap: Record<string, number> = {};
    for (const item of get(downloadStore)) {
        if (['active', 'queued', 'paused'].includes(item.status)) {
            activeDlMap[item.id] = Math.round(item.progress || 0);
        }
    }

    updateLocalDeviceState({
        installedGameIds: installedIds,
        runningGameId: runningList[0] ?? null,
        activeDownloads: activeDlMap
    });
}

/**
 * Helper Method: Runs a command of another device
 * @param cmd: RemoteDeviceCommand command
 */
async function handleIncomingRemoteCommand(cmd: RemoteDeviceCommand) {
    const jwt = localStorage.getItem('authToken') || '';
    if (!jwt) return;

    if (cmd.type === 'DOWNLOAD_GAME' && cmd.gameId) {
        const allGames = await fetchAllGames().catch(() => []);
        const target = allGames.find(g => g.id === cmd.gameId);
        if (target) {
            downloadStore.enqueueGame({
                id: target.id,
                title: target.title,
                coverID: target.coverID || target.coverMediaId || null,
                bannerID: target.bannerID || target.bannerMediaId || null,
                totalMB: parseFloat(target.mntSize || '0')
            });
            syncPresenceFromStores();
        }
    } else if (cmd.type === 'START_REMOTE_PLAY' && cmd.gameId && cmd.sessionId) {
        const cw = cmd.clientWidth || 1280;
        const ch = cmd.clientHeight || 800;
        const ourDeviceId = (await ensureLocalDevice()).id;
        const remoteDeviceId = cmd.sourceDeviceId;

        // First register the viewer's resolution, the game is then launched in a headless gamescope of exactly
        // that size, open the P2P tunnel and create the viewer's controller, must finish BEFORE launching
        try {
            await startRemotePlayHost({
                ourDeviceId,
                remoteDeviceId,
                gameId: cmd.gameId,
                sessionId: cmd.sessionId,
                clientWidth: cw,
                clientHeight: ch,
                bitrateKbps: cmd.bitrateKbps ?? undefined,
                codec: cmd.codec === 'h264' ? 'h264' : 'jpeg',
                maxFps: typeof cmd.maxFps === 'number' ? cmd.maxFps : 60,
                jwt
            });
        } catch (e) {
            console.error('Failed to start Remote Play host engine:', e);
            await stopRemotePlaySession().catch(() => {});
            return;
        }

        // Then launch the game in its headless gamescope, unless it already runs, then it must be one started for
        // Remote Play earlier, a game running normally on this desktop cannot be streamed
        const currentlyRunning = get(running).includes(cmd.gameId);
        if (!currentlyRunning && cmd.launchMode !== 'attach') {
            const owned = await fetchOwnedGames().catch(() => []);
            const match = owned.find(o => o.gameUUID === cmd.gameId);
            if (match) {
                try {
                    // Save conflicts are decided by the player watching, on the viewer device
                    const allGames = await fetchAllGames().catch(() => []);
                    const title = allGames.find((g) => g.id === cmd.gameId)?.title ?? '';
                    await launchWithSaveDecisions(cmd.gameId, match.owningGameUUID, jwt,
                        askRemoteViewer(remoteDeviceId, cmd.gameId, title));
                } catch (e) {
                    console.error('Remote Play game launch failed:', e);
                    await stopRemotePlaySession().catch(() => {});
                    return;
                }
            }
        }

        // Last capture the game's picture and sound and start streaming
        try {
            await beginRemotePlayStream(cmd.sessionId);
            hosted.set({ gameId: cmd.gameId, sessionId: cmd.sessionId });
            updateLocalDeviceState({
                remotePlayActive: true,
                activeStreamSessionId: cmd.sessionId
            });
        } catch (e) {
            console.error('Failed to begin Remote Play stream:', e);
            await stopRemotePlaySession().catch(() => {});
        }
    } else if (cmd.type === 'STOP_REMOTE_PLAY') {
        hosted.set(null);
        await stopRemotePlaySession().catch(() => {});
        updateLocalDeviceState({
            remotePlayActive: false,
            activeStreamSessionId: null
        });
    }
}

/**
 * Helper Method: Reloads game configs
 */
async function refreshGames() {
    try {
        games.set(await listGameConfigs());
        syncPresenceFromStores();
    } catch (error) {
        console.error('Could not load game configs:', error);
    }
}

/**
 * Helper Method: Reloads runtimes
 */
async function refreshRuntimes() {
    try {
        runtimes.set(await listRuntimes());
    } catch (error) {
        console.error('Could not load runtimes:', error);
    }
}

/**
 * Helper Method: Reloads executors
 */
async function refreshExecutors() {
    try {
        executors.set(await listExecutors());
    } catch (error) {
        console.error('Could not load local executors:', error);
    }
}

/**
 * Helper Method: Reloads running games
 */
async function refreshRunning() {
    try {
        running.set(await runningGames());
        syncPresenceFromStores();
    } catch (error) {
        console.error('Could not load running games:', error);
    }
}

/**
 * Reloads the whole library
 */
export async function refreshLibrary() {
    if (!isScopeReady()) return;
    await Promise.all([refreshGames(), refreshRuntimes(), refreshExecutors(), refreshRunning()]);
}

/**
 * Storage folder + server + user the stores were loaded for
 */
let hydratedScope = '';

/**
 * Helper Method: Key of the current library scope
 * @return string Key
 */
function scopeKey(): string {
    const scope = getScope();
    return `${scope.basePath}\n${scope.serverUrl}\n${scope.userId}`;
}

/**
 * Loads the library once per scope
 */
export async function hydrateLibrary() {
    if (!isScopeReady()) return;
    hydratedScope = scopeKey();
    try {
        await verifyLibrary();
    } catch (error) {
        console.error('Library verification failed:', error);
    }
    await refreshLibrary();
    if (browser) {
        startDevicePresenceLoop();
    }
}

/**
 * Loads the library again when storage folder, server or user changed
 * otherwise the stores keep the old library and show wrong install states
 */
export async function syncLibraryScope() {
    if (!isScopeReady() || scopeKey() === hydratedScope) return;
    games.set({});
    runtimes.set({});
    executors.set({});
    cachedOwnedGamesList.set([]);
    cachedSidebarAvailableGenres.set([]);
    await hydrateLibrary();
    await downloadStore.hydrate();
}

let checking = false;

/**
 * Brings the installed flags in line with the games folder
 * A folder copied in by hand and named with the game id shows as installed, a deleted one as not installed
 * Only the flag, a missing prefix is reported at start and "Reinitialize" sets the game up
 */
export async function checkGameFolders() {
    if (!browser || checking || !isScopeReady()) return;
    checking = true;
    try {
        const report = await verifyLibrary();
        if (report?.games_found?.length || report?.games_reset?.length) await refreshGames();
        if (report?.runtimes_removed?.length) await refreshRuntimes();
    } catch (error) {
        console.warn('Could not check the games folder:', error);
    } finally {
        checking = false;
    }
}

const WATCH_INTERVAL_MS = 10_000;
let watchTimer: ReturnType<typeof setInterval> | null = null;

/**
 * Main window: keeps the library in step with the disk while the client runs, new game folders, another scope
 * Cheap: one directory listing, the config is only written when something changed
 */
export function startLibraryWatch() {
    if (!browser || watchTimer) return;
    /**
     * Helper Method: Syncs the scope and checks game folders
     */
    const tick = () => {
        void syncLibraryScope().then(() => checkGameFolders());
    };
    watchTimer = setInterval(tick, WATCH_INTERVAL_MS);
    window.addEventListener('focus', tick);
}

/**
 * Marks a game as removed
 * @param gameId: string game id
 */
export function markUninstalled(gameId: string) {
    games.update((current) => {
        const config = current[gameId];
        if (!config) return current;
        return { ...current, [gameId]: { ...config, installed: false, installed_at: null } };
    });
    syncPresenceFromStores();
}

if (browser) {
    startDevicePresenceLoop();
    onRemoteDeviceCommand((cmd) => {
        void handleIncomingRemoteCommand(cmd);
    });
    installRemoteSaveConflictHandlers();

    downloadStore.subscribe(() => {
        syncPresenceFromStores();
    });

    void listen('download-complete', (event: any) => {
        const kind = event.payload?.kind;
        // An executor counts a runtime only once its steps ran for it, the executors carry that state
        if (kind === 'runtime') {
            void refreshRuntimes();
            void refreshExecutors();
        } else void refreshGames();
    });

    // Every finished installation, download, import, a folder copied in by hand
    void listen('game-installed', () => {
        void refreshGames();
    });

    void listen('game-started', (event: any) => {
        const gameId = event.payload?.gameId;
        if (gameId) {
            running.update((ids) => (ids.includes(gameId) ? ids : [...ids, gameId]));
            syncPresenceFromStores();
        }
    });

    void listen('game-exited', (event: any) => {
        const gameId = event.payload?.gameId;
        if (gameId) running.update((ids) => ids.filter((id) => id !== gameId));
        updateLocalDeviceState({ remotePlayActive: false, activeStreamSessionId: null });
        void refreshGames();
    });

    void listen('fream://remote-play-stopped', () => {
        hosted.set(null);
        updateLocalDeviceState({ remotePlayActive: false, activeStreamSessionId: null });
    });
}