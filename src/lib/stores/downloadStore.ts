import { writable, get } from 'svelte/store';
import { browser } from '$app/env';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { t } from 'svelte-i18n';
import { getAuthToken } from '#lib/api.ts';
import { formatDuration, formatSpeed } from '#lib/utils/format.ts';
import { isScopeReady } from '#lib/tauri/scope.ts';
import {
    cancelDownload,
    pauseDownload,
    scanResumableDownloads,
    setDownloadSettings,
    startGameDownload,
    startGameImport,
    startRuntimeDownload
} from '#lib/tauri/library.ts';
import type { TaskKind } from '#lib/types.ts';

export type DownloadStatus = 'active' | 'queued' | 'paused' | 'completed' | 'error';
export type DownloadPhase = 'downloading' | 'extracting' | 'finishing' | 'installing';

/**
 * Download in the queue
 */
export interface DownloadItem {
    id: string;
    kind: TaskKind;
    title: string;
    coverID: string | null;
    bannerID: string | null;
    status: DownloadStatus;
    progress: number;
    downloadedMB: number;
    totalMB: number;
    speed: string;
    diskSpeed: string;
    rawSpeed: number;
    rawDiskSpeed: number;
    timeRemaining: string;
    phase: DownloadPhase;
    error?: string;

    // Runtime downloads only
    runtimeName?: string;
    runtimeKind?: string;
    version?: string;
    downloadUrl?: string;
    archiveType?: string;

    // Manual import from a folder, instead of the server
    importSource?: string;
    importDelete?: boolean;
}

/**
 * Game to download
 */
export interface GameDownloadRequest {
    id: string;
    title: string;
    coverID: string | null;
    bannerID: string | null;
    totalMB: number;
}

/**
 * Game to import from a folder
 */
export interface GameImportRequest extends GameDownloadRequest {
    /**
     * Folder with `manifest.sha256` and the chunks
     */
    sourceDir: string;
    /**
     * Delete each chunk once it is extracted
     */
    deleteChunks: boolean;
}

/**
 * Runtime to download
 */
export interface RuntimeDownloadRequest {
    runtimeId: string;
    runtimeName?: string;
    runtimeKind: string;
    version: string;
    title: string;
    downloadUrl: string;
    archiveType: string;
}

const THREADS_KEY = 'downloadThreads';
const SPEED_LIMIT_KEY = 'downloadSpeedLimitMB';

export const MIN_THREADS = 1;
export const MAX_THREADS = 6;
const DEFAULT_THREADS = 3;

/**
 * Threads in the allowed range
 * @param value: number wanted threads
 * @return number Threads
 */
export function clampThreads(value: number): number {
    if (!Number.isFinite(value)) return DEFAULT_THREADS;
    return Math.min(MAX_THREADS, Math.max(MIN_THREADS, Math.round(value)));
}

/**
 * Speed limit in the allowed range
 * @param valueMB: number MB/s, 0 for none
 * @return number MB/s
 */
export function clampSpeedLimit(valueMB: number): number {
    if (!Number.isFinite(valueMB) || valueMB <= 0) return 0;
    return Math.round(valueMB * 10) / 10;
}

/**
 * Helper Method: Number from local storage
 * @param key: string key
 * @param fallback: number default
 * @return number Number
 */
function loadNumber(key: string, fallback: number): number {
    if (!browser) return fallback;
    const stored = Number(localStorage.getItem(key));
    return Number.isFinite(stored) ? stored : fallback;
}

export const downloadThreads = writable<number>(clampThreads(loadNumber(THREADS_KEY, DEFAULT_THREADS)));
export const downloadSpeedLimitMB = writable<number>(clampSpeedLimit(loadNumber(SPEED_LIMIT_KEY, 0)));

/**
 * Helper Method: Speed limit in bytes
 * @param valueMB: number MB/s
 * @return number Bytes per second, 0 for none
 */
function speedLimitBytes(valueMB: number): number {
    return Math.round(valueMB * 1024 * 1024);
}

if (browser) {
    downloadThreads.subscribe(value => localStorage.setItem(THREADS_KEY, String(value)));
    downloadSpeedLimitMB.subscribe(value => localStorage.setItem(SPEED_LIMIT_KEY, String(value)));
    // Running downloads take the new values at once, no pause / resume needed, from the in-game overlay the
    // command is forwarded to the client, which runs the downloads
    let lastSent = '';
    /**
     * Helper Method: Sends threads and limit to the backend if changed
     */
    const sendSettings = () => {
        const threads = get(downloadThreads);
        const speed = speedLimitBytes(get(downloadSpeedLimitMB));
        const key = `${threads}/${speed}`;
        if (key === lastSent) return;
        lastSent = key;
        void setDownloadSettings(threads, speed).catch(error => console.warn('set_download_settings:', error));
    };
    downloadThreads.subscribe(sendSettings);
    downloadSpeedLimitMB.subscribe(sendSettings);
}

/**
 * Client side: settings changed in the in-game overlay arrive as storage writes, the stores follow them
 */
export function reloadDownloadSettings(key: string) {
    if (key === THREADS_KEY) downloadThreads.set(clampThreads(loadNumber(THREADS_KEY, DEFAULT_THREADS)));
    if (key === SPEED_LIMIT_KEY) downloadSpeedLimitMB.set(clampSpeedLimit(loadNumber(SPEED_LIMIT_KEY, 0)));
}

/**
 * Net and disk speed at a moment
 */
interface SpeedSample {
    net: number;
    disk: number;
}

let pendingSamples: SpeedSample[] = [];

/**
 * Average speed since the last sample
 * @return SpeedSample Sample
 */
export function takeSpeedSample(): SpeedSample {
    if (pendingSamples.length === 0) return { net: 0, disk: 0 };

    const samples = pendingSamples;
    pendingSamples = [];
    const net = samples.reduce((sum, s) => sum + s.net, 0) / samples.length;
    const disk = samples.reduce((sum, s) => sum + s.disk, 0) / samples.length;
    return { net, disk };
}

/**
 * Helper Method: Translated text
 * @param key: string i18n key
 * @param values: Record<string, string | number> placeholders
 * @return string Text
 */
function translate(key: string, values?: Record<string, string | number>): string {
    try {
        return get(t)(key, values ? { values } : undefined) as string;
    } catch {
        return key;
    }
}

/**
 * Helper Method: Remaining time text
 * @param phase: DownloadPhase phase
 * @param etaSeconds: number seconds left
 * @return string Text
 */
function describeRemaining(phase: DownloadPhase, etaSeconds: number): string {
    if (phase === 'finishing' || phase === 'installing') return translate('downloads.finishing');
    if (!etaSeconds) return translate('downloads.calculating');

    const time = formatDuration(etaSeconds);
    return phase === 'extracting'
        ? translate('downloads.extracting_eta', { time })
        : translate('downloads.eta', { time });
}

/**
 * Helper Method: Download queue of the client
 * @return Store
 */
function createDownloadStore() {
    const store = writable<DownloadItem[]>([]);
    const { subscribe, update } = store;

    /**
     * Helper Method: Current list
     * @return Items
     */
    const items = () => get(store);

    /**
     * Helper Method: Changes an item
     * @param id: string item id
     * @param changes: Partial<DownloadItem> fields
     */
    function patch(id: string, changes: Partial<DownloadItem>) {
        update(list => list.map(item => (item.id === id ? { ...item, ...changes } : item)));
    }

    /**
     * Helper Method: Changes an item in an allowed state
     * @param id: string item id
     * @param allowed: DownloadStatus[] allowed states
     * @param changes: Partial<DownloadItem> fields
     */
    function patchIf(id: string, allowed: DownloadStatus[], changes: Partial<DownloadItem>) {
        const item = items().find(entry => entry.id === id);
        if (item && allowed.includes(item.status)) patch(id, changes);
    }

    const idle: Partial<DownloadItem> = {
        speed: formatSpeed(0),
        diskSpeed: formatSpeed(0),
        rawSpeed: 0,
        rawDiskSpeed: 0
    };

    /**
     * Helper Method: Starts the next queued download if none runs
     */
    function startNext() {
        if (items().some(item => item.status === 'active')) return;
        const next = items().find(item => item.status === 'queued');
        if (next) void launch(next.id);
    }

    /**
     * Helper Method: Starts a download in the backend
     * @param id: string item id
     */
    async function launch(id: string) {
        const item = items().find(entry => entry.id === id);
        if (!item) return;

        patch(id, {
            ...idle,
            status: 'active',
            phase: 'downloading',
            error: undefined,
            timeRemaining: translate('downloads.calculating')
        });

        const maxSpeedBytes = speedLimitBytes(get(downloadSpeedLimitMB));

        try {
            const token = getAuthToken();
            if (!token) {
                patch(id, { ...idle, status: 'error', error: translate('error.missing_token') });
                return;
            }
            if (item.kind === 'runtime') {
                await startRuntimeDownload({
                    runtimeId: item.id,
                    runtimeName: item.runtimeName ?? item.title,
                    runtimeKind: item.runtimeKind ?? 'proton',
                    version: item.version ?? item.title,
                    title: item.title,
                    downloadUrl: item.downloadUrl!,
                    archiveType: item.archiveType!,
                    token: token,
                    maxSpeedBytes,
                });
            } else if (item.importSource) {
                await startGameImport({
                    gameId: item.id,
                    title: item.title,
                    totalMb: item.totalMB,
                    token,
                    sourceDir: item.importSource,
                    deleteChunks: Boolean(item.importDelete)
                });
            } else {
                await startGameDownload({
                    gameId: item.id,
                    title: item.title,
                    totalMb: item.totalMB,
                    token,
                    concurrentWorkers: get(downloadThreads),
                    maxSpeedBytes
                });
            }
        } catch (error) {
            console.error('Download failed to start:', error);
            patch(id, {
                ...idle,
                status: 'error',
                error: String(error),
                timeRemaining: translate('downloads.failed')
            });
            startNext();
        }
    }

    if (browser) {
        void listen('download-progress', (event: any) => {
            const {
                id,
                progress,
                downloadedMB,
                rawSpeed,
                rawDiskSpeed,
                etaSeconds,
                phase,
                totalChunks,
                retryInSeconds,
                retryAttempt,
                retryMax
            } = event.payload;
            const item = items().find(entry => entry.id === id);

            if (!item || (item.status !== 'active' && item.status !== 'queued')) return;

            pendingSamples.push({ net: rawSpeed || 0, disk: rawDiskSpeed || 0 });

            const updates: Partial<DownloadItem> = {
                status: 'active',
                progress,
                downloadedMB,
                rawSpeed: rawSpeed || 0,
                rawDiskSpeed: rawDiskSpeed || 0,
                speed: formatSpeed(rawSpeed || 0),
                diskSpeed: formatSpeed(rawDiskSpeed || 0),
                phase: phase || 'downloading',
                timeRemaining: retryInSeconds
                    ? translate('downloads.retrying', {
                          seconds: retryInSeconds,
                          attempt: retryAttempt,
                          max: retryMax
                      })
                    : describeRemaining(phase || 'downloading', etaSeconds || 0)
            };

            if (item.kind === 'runtime' && totalChunks) {
                updates.totalMB = totalChunks;
            }

            patch(id, updates);
        });

        void listen('download-paused', (event: any) => {
            patchIf(event.payload.id, ['active', 'queued'], {
                ...idle,
                status: 'paused',
                timeRemaining: translate('downloads.paused')
            });
        });

        void listen('download-complete', (event: any) => {
            patch(event.payload.id, {
                ...idle,
                status: 'completed',
                progress: 100,
                phase: 'finishing',
                timeRemaining: translate('downloads.completed')
            });
            startNext();
        });

        void listen('download-cancelled', (event: any) => {
            update(list => list.filter(item => item.id !== event.payload.id));
            startNext();
        });

        // A download that failed for good, all retries used up, disk full is paused with the reason and can
        // be resumed later, the next one in the queue starts
        void listen('download-error', (event: any) => {
            const { id, message } = event.payload;
            console.error(`Download ${id} failed:`, message);
            patch(id, {
                ...idle,
                status: 'paused',
                error: message,
                timeRemaining: message
            });
            startNext();
        });
    }

    /**
     * Adds a download unless it is already in the queue, queued / active / paused, a finished or failed entry of the
     * same id is replaced: after uninstalling, the old "completed" entry stayed in the list until a reload and
     * swallowed every new install of that game, the button did nothing
     */
    function add(item: DownloadItem, autoStart: boolean) {
        const existing = items().find(entry => entry.id === item.id);
        if (existing && existing.status !== 'completed' && existing.status !== 'error') return;
        const busy = items().some(entry => entry.status === 'active');

        update(list => [...list.filter(entry => entry.id !== item.id), item]);

        if (autoStart && !busy) void launch(item.id);
    }

    return {
        subscribe,

        async hydrate() {
            if (!isScopeReady()) return;
            try {
                const resumable = await scanResumableDownloads();
                for (const entry of resumable) {
                    add(
                        {
                            id: entry.id,
                            kind: entry.kind,
                            title: entry.title,
                            coverID: null,
                            bannerID: null,
                            status: 'paused',
                            progress: entry.progress,
                            downloadedMB: entry.downloaded_mb,
                            totalMB: entry.total_mb,
                            phase: 'downloading',
                            timeRemaining: translate('downloads.paused'),
                            downloadUrl: entry.download_url ?? undefined,
                            archiveType: entry.archive_type ?? undefined,
                            runtimeKind: entry.runtime_kind ?? undefined,
                            version: entry.runtime_version ?? undefined,
                            importSource: entry.import_source ?? undefined,
                            importDelete: Boolean(entry.import_delete),
                            ...idle
                        } as DownloadItem,
                        false
                    );
                }
            } catch (error) {
                console.error('Could not restore interrupted downloads:', error);
            }
        },

        decorate(covers: Record<string, { coverID: string | null; bannerID: string | null; title?: string }>) {
            update(list =>
                list.map(item => {
                    const info = covers[item.id];
                    if (!info) return item;
                    return {
                        ...item,
                        coverID: item.coverID ?? info.coverID,
                        bannerID: item.bannerID ?? info.bannerID,
                        title: info.title || item.title
                    };
                })
            );
        },

        enqueueGame(request: GameDownloadRequest) {
            if (!isScopeReady()) throw new Error(translate('error.storage_not_set'));
            add(
                {
                    ...request,
                    ...idle,
                    kind: 'game',
                    status: 'queued',
                    progress: 0,
                    downloadedMB: 0,
                    phase: 'downloading',
                    timeRemaining: translate('downloads.outstanding')
                } as DownloadItem,
                true
            );
        },

        enqueueImport(request: GameImportRequest) {
            if (!isScopeReady()) throw new Error(translate('error.storage_not_set'));
            const { sourceDir, deleteChunks, ...game } = request;
            add(
                {
                    ...game,
                    ...idle,
                    kind: 'game',
                    status: 'queued',
                    progress: 0,
                    downloadedMB: 0,
                    phase: 'downloading',
                    timeRemaining: translate('downloads.outstanding'),
                    importSource: sourceDir,
                    importDelete: deleteChunks
                } as DownloadItem,
                true
            );
        },

        enqueueRuntime(request: RuntimeDownloadRequest) {
            if (!isScopeReady()) throw new Error(translate('error.storage_not_set'));
            add(
                {
                    ...idle,
                    id: request.runtimeId,
                    runtimeName: request.runtimeName ?? request.title,
                    kind: 'runtime',
                    title: request.title,
                    coverID: null,
                    bannerID: null,
                    status: 'queued',
                    progress: 0,
                    downloadedMB: 0,
                    totalMB: 0,
                    phase: 'downloading',
                    timeRemaining: translate('downloads.outstanding'),
                    runtimeKind: request.runtimeKind,
                    version: request.version,
                    downloadUrl: request.downloadUrl,
                    archiveType: request.archiveType,
                } as DownloadItem,
                true
            );
        },

        async pause(id: string) {
            try {
                await pauseDownload(id);
            } catch (error) {
                console.warn('pause_download:', error);
            }
            patchIf(id, ['active', 'queued'], {
                ...idle,
                status: 'paused',
                timeRemaining: translate('downloads.paused')
            });
        },

        async resume(id: string) {
            const busy = items().some(item => item.status === 'active' && item.id !== id);
            if (busy) {
                patch(id, { ...idle, status: 'queued', timeRemaining: translate('downloads.outstanding') });
                return;
            }
            await launch(id);
        },

        async cancel(id: string) {
            const item = items().find(entry => entry.id === id);
            if (!item) return;

            update(list => list.filter(entry => entry.id !== id));
            try {
                await cancelDownload(id, item.kind);
            } catch (error) {
                console.error('cancel_download failed:', error);
            }
            startNext();
        },

        moveUp(id: string) {
            update(list => {
                const index = list.findIndex(item => item.id === id);
                if (index < 0 || list[index].status !== 'queued') return list;

                const previous = list
                    .slice(0, index)
                    .reduce((found, item, i) => (item.status === 'queued' ? i : found), -1);
                if (previous < 0) return list;

                const reordered = [...list];
                [reordered[previous], reordered[index]] = [reordered[index], reordered[previous]];
                return reordered;
            });
        },

        clearCompleted() {
            update(list => list.filter(item => item.status !== 'completed'));
        }
    };
}

export type DownloadStore = ReturnType<typeof createDownloadStore>;

/**
 * Operations of the client's queue that pages of the in-game overlay may run, see `runOverlayDownloadOp`.
 */
export type OverlayDownloadOp =
    | 'snapshot'
    | 'enqueueGame'
    | 'enqueueImport'
    | 'enqueueRuntime'
    | 'pause'
    | 'resume'
    | 'cancel'
    | 'moveUp'
    | 'clearCompleted';

/**
 * Event of the client's main window with its whole queue, forwarded to the overlay by the bridge
 */
export const DOWNLOAD_QUEUE_EVENT = 'fream://download-queue';

/**
 * A page inside the in-game overlay, its own process, every Fream page there is an iframe of `/overlay`.
 */
function insideOverlay(): boolean {
    if (!browser) return false;
    try {
        return !!window.top && window.top.location.pathname.startsWith('/overlay');
    } catch {
        return false;
    }
}

/**
 * The queue as seen from the in-game overlay: a mirror of the client's queue, every overlay window is its own
 * page with its own store, and downloads started there ran in the client without ever appearing in its download
 * manager, the client ignored their progress events, the id was not in its list, now every action runs on the
 * client's store, over the bridge and the client sends its list back on every change
 */
function createRemoteDownloadStore(): DownloadStore {
    const store = writable<DownloadItem[]>([]);
    /**
     * Helper Method: Runs an action in the client
     * @param op: OverlayDownloadOp action
     * @param args: unknown[] arguments
     * @return Promise of the result
     */
    const call = (op: OverlayDownloadOp, args: unknown[] = []) =>
        invoke('__overlay_downloads', { op, args }) as Promise<unknown>;
    /**
     * Helper Method: Runs an action, errors logged
     * @param op: OverlayDownloadOp action
     * @param args: unknown[] arguments
     * @return Promise
     */
    const run = (op: OverlayDownloadOp, ...args: unknown[]) =>
        call(op, args).catch((error) => console.error(`Download action ${op} failed in the client:`, error));

    if (browser) {
        void listen<DownloadItem[]>(DOWNLOAD_QUEUE_EVENT, (event) => store.set(event.payload ?? []));
        void call('snapshot')
            .then((list) => store.set((list as DownloadItem[]) ?? []))
            .catch((error) => console.error('Could not load the client\'s download queue:', error));
        // The speed graph of the downloads page samples the progress events, forwarded by the bridge
        void listen('download-progress', (event: any) => {
            pendingSamples.push({ net: event.payload?.rawSpeed || 0, disk: event.payload?.rawDiskSpeed || 0 });
        });
    }

    /**
     * Helper Method: Adds to the client queue
     * @param op: object enqueue action
     * @param request: unknown request
     */
    const enqueue = (op: 'enqueueGame' | 'enqueueImport' | 'enqueueRuntime', request: unknown) => {
        if (!isScopeReady()) throw new Error(translate('error.storage_not_set'));
        void run(op, request);
    };

    return {
        subscribe: store.subscribe,
        // The client restores interrupted downloads and adds the covers itself
        async hydrate() {},
        decorate() {},
        enqueueGame: (request: GameDownloadRequest) => enqueue('enqueueGame', request),
        enqueueImport: (request: GameImportRequest) => enqueue('enqueueImport', request),
        enqueueRuntime: (request: RuntimeDownloadRequest) => enqueue('enqueueRuntime', request),
        pause: async (id: string) => void (await run('pause', id)),
        resume: async (id: string) => void (await run('resume', id)),
        cancel: async (id: string) => void (await run('cancel', id)),
        moveUp: (id: string) => void run('moveUp', id),
        clearCompleted: () => void run('clearCompleted')
    };
}

export const downloadStore: DownloadStore = insideOverlay() ? createRemoteDownloadStore() : createDownloadStore();

/**
 * Client side: runs a download action of an overlay page on the client's own queue
 */
export async function runOverlayDownloadOp(op: OverlayDownloadOp, args: unknown[]): Promise<unknown> {
    const store = downloadStore;
    switch (op) {
        case 'snapshot':
            return get(store);
        case 'enqueueGame':
            return store.enqueueGame(args[0] as GameDownloadRequest);
        case 'enqueueImport':
            return store.enqueueImport(args[0] as GameImportRequest);
        case 'enqueueRuntime':
            return store.enqueueRuntime(args[0] as RuntimeDownloadRequest);
        case 'pause':
            return store.pause(String(args[0]));
        case 'resume':
            return store.resume(String(args[0]));
        case 'cancel':
            return store.cancel(String(args[0]));
        case 'moveUp':
            return store.moveUp(String(args[0]));
        case 'clearCompleted':
            return store.clearCompleted();
        default:
            throw new Error(`unknown download action ${String(op)}`);
    }
}