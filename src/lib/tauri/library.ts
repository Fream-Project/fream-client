import { invoke } from '@tauri-apps/api/core';
import { getScope, type LibraryScope, ACTIVE_SERVER_KEY, DEFAULT_SERVER } from './scope';
import type {
    GameConfig,
    GameExecutor,
    LaunchInfo,
    MissingRuntimeInfo,
    Readiness,
    ResumableDownload,
    RuntimeConfig,
    SaveEntryInfo,
    SaveResolution,
    SyncReport,
    TaskKind,
    VerifyReport
} from '#lib/types.ts';

/**
 * Sets up the library folder
 * @param basePath: string storage root
 * @param serverId: string server
 * @param userId: string user
 * @return Promise<string> Library path
 */
export async function initLibraryStorage(basePath: string, serverId: string, userId: string): Promise<string> {
    return invoke('init_library_storage', { basePath, serverId, userId });
}

/**
 * Checks the library against the disk
 * @param scope: LibraryScope library scope
 * @return Promise<VerifyReport> Report
 */
export async function verifyLibrary(scope: LibraryScope = getScope()): Promise<VerifyReport> {
    return invoke('verify_library', scope);
}

/**
 * Local config of a game
 * @param gameId: string game id
 * @param scope: LibraryScope library scope
 * @return Promise<GameConfig> Game config
 */
export async function getGameConfig(gameId: string, scope: LibraryScope = getScope()): Promise<GameConfig> {
    return invoke('get_game_config', { ...scope, gameId });
}

/**
 * Local configs of all games
 * @param scope: LibraryScope library scope
 * @return Promise<Record<string, GameConfig>> Map id to config
 */
export async function listGameConfigs(scope: LibraryScope = getScope()): Promise<Record<string, GameConfig>> {
    return invoke('list_game_configs', scope);
}

/**
 * Saves the local config of a game
 * @param gameId: string game id
 * @param config: GameConfig config
 * @param scope: LibraryScope library scope
 */
export async function updateGameConfig(
    gameId: string,
    config: GameConfig,
    scope: LibraryScope = getScope()
): Promise<void> {
    return invoke('update_game_config', { ...scope, gameId, config });
}

/**
 * Deletes a game
 * @param gameId: string game id
 * @param scope: LibraryScope library scope
 */
export async function uninstallGame(gameId: string, scope: LibraryScope = getScope()): Promise<void> {
    return invoke('uninstall_game', { ...scope, gameId });
}

/**
 * Installed runtimes
 * @param scope: LibraryScope library scope
 * @return Promise<Record<string, RuntimeConfig>> Map id to runtime
 */
export async function listRuntimes(scope: LibraryScope = getScope()): Promise<Record<string, RuntimeConfig>> {
    return invoke('list_runtimes', scope);
}

/**
 * Deletes a runtime
 * @param runtimeId: string runtime id
 * @param scope: LibraryScope library scope
 */
export async function removeRuntime(runtimeId: string, scope: LibraryScope = getScope()): Promise<void> {
    return invoke('remove_runtime', { ...scope, runtimeId });
}

// executors

/**
 * Stored executors
 * @param scope: LibraryScope library scope
 * @return Promise<Record<string, GameExecutor>> Map id to executor
 */
export async function listExecutors(scope: LibraryScope = getScope()): Promise<Record<string, GameExecutor>> {
    return invoke('list_executors', scope);
}

/**
 * Stores an executor
 * @param executorId: string executor id
 * @param executor: GameExecutor executor
 * @param scope: LibraryScope library scope
 */
export async function saveLocalExecutor(
    executorId: string,
    executor: GameExecutor,
    scope: LibraryScope = getScope()
): Promise<void> {
    return invoke('save_local_executor', { ...scope, executorId, executor });
}

/**
 * Loads an executor from the server
 * @param executorId: string executor id
 * @param jwt: string JWT
 * @param scope: LibraryScope library scope
 * @return Promise<GameExecutor> Executor
 */
export async function syncExecutorFromServer(
    executorId: string,
    jwt: string,
    scope: LibraryScope = getScope()
): Promise<GameExecutor> {
    return invoke('sync_executor_plan', { ...scope, executorId, jwt });
}

/**
 * Runtimes of a local executor that are not installed yet, with their download information
 */
export async function executorMissingRuntimes(
    executorId: string,
    jwt: string,
    scope: LibraryScope = getScope()
): Promise<MissingRuntimeInfo[]> {
    return invoke('executor_missing_runtimes', { ...scope, executorId, jwt });
}

/**
 * Loads all executors from the server
 * @param jwt: string JWT
 * @param forceOverwrite: boolean replace local changes
 * @param scope: LibraryScope library scope
 * @return Promise<Record<string, GameExecutor>> Map id to executor
 */
export async function syncAllExecutorsFromServer(
    jwt: string,
    forceOverwrite = false,
    scope: LibraryScope = getScope()
): Promise<Record<string, GameExecutor>> {
    return invoke('sync_all_executors', { ...scope, jwt, forceOverwrite });
}

// execution and downloads

/**
 * Downloads that can continue
 * @param scope: LibraryScope library scope
 * @return Promise<ResumableDownload[]> Downloads
 */
export async function scanResumableDownloads(
    scope: LibraryScope = getScope()
): Promise<ResumableDownload[]> {
    return invoke('scan_resumable_downloads', scope);
}

/**
 * What is missing to start a game
 * @param gameId: string game id
 * @param jwt: string JWT
 * @param scope: LibraryScope library scope
 * @return Promise<Readiness> Readiness
 */
export async function checkGameReadiness(
    gameId: string,
    jwt: string,
    scope: LibraryScope = getScope()
): Promise<Readiness> {
    return invoke('check_game_readiness', { ...scope, gameId, jwt });
}

/**
 * Starts a game. Rejects with `LaunchError` `saveConflict` when saves changed locally and in the cloud: ask the
 * player and call again with `saveResolutions`, by entry name
 */
export async function launchGame(
    gameId: string,
    owningGameId: string,
    jwt: string,
    extraLaunchArgs: string | null = null,
    saveResolutions: Record<string, SaveResolution> | null = null,
    scope: LibraryScope = getScope()
): Promise<LaunchInfo> {
    return invoke('launch_game', {
        ...scope,
        gameId,
        owningGameId,
        jwt,
        extraLaunchArgs,
        saveResolutions
    });
}

/**
 * Stops a running game
 * @param gameId: string game id
 */
export async function stopGame(gameId: string): Promise<void> {
    return invoke('stop_game', { gameId });
}

/**
 * Ids of running games
 * @return Promise<string[]> Game ids
 */
export async function runningGames(): Promise<string[]> {
    return invoke('running_games');
}

/**
 * Starts downloading a game
 * @param params: object game, server and paths
 */
export async function startGameDownload(params: {
    gameId: string;
    title: string;
    totalMb: number;
    token: string;
    concurrentWorkers: number;
    maxSpeedBytes: number;
    scope?: LibraryScope;
}): Promise<void> {
    const scope = params.scope ?? getScope();
    return invoke('start_download', {
        gameId: params.gameId,
        title: params.title,
        totalMb: params.totalMb,
        serverUrl: scope.serverUrl,
        token: params.token,
        userId: scope.userId,
        storagePath: scope.basePath,
        concurrentWorkers: params.concurrentWorkers,
        maxSpeedBytes: params.maxSpeedBytes
    });
}

/**
 * Installs a game from a folder with `manifest.sha256` and its chunks, as an entry of the download queue
 */
export async function startGameImport(params: {
    gameId: string;
    title: string;
    totalMb: number;
    token: string;
    sourceDir: string;
    deleteChunks: boolean;
}): Promise<void> {
    const scope = getScope();
    return invoke('start_import', {
        gameId: params.gameId,
        title: params.title,
        totalMb: params.totalMb,
        sourceDir: params.sourceDir,
        deleteChunks: params.deleteChunks,
        serverUrl: scope.serverUrl,
        token: params.token,
        userId: scope.userId,
        storagePath: scope.basePath
    });
}

/**
 * Result of checking an import folder
 */
export interface ImportCheck {
    chunks: number;
    missing: number;
    totalMb: number;
    firstMissing: string | null;
}

/**
 * Whether a folder holds a manifest and all of its chunks, shown before an import starts
 */
export async function checkImportSource(sourceDir: string): Promise<ImportCheck> {
    return invoke('check_import_source', { sourceDir });
}

/**
 * Starts downloading a runtime
 * @param params: object runtime, server and paths
 */
export async function startRuntimeDownload(params: {
    runtimeId: string;
    runtimeName?: string;
    runtimeKind: string;
    version: string;
    title: string;
    downloadUrl: string;
    archiveType: string;
    token?: string;
    maxSpeedBytes?: number;
}): Promise<void> {
    const scope = getScope();
    return invoke('start_runtime_download', {
        runtimeId: params.runtimeId,
        runtimeName: params.runtimeName ?? null,
        runtimeKind: params.runtimeKind,
        version: params.version,
        title: params.title,
        downloadUrl: params.downloadUrl,
        archiveType: params.archiveType,
        serverUrl: scope.serverUrl,
        userId: scope.userId,
        storagePath: scope.basePath,
        token: params.token ?? null,
        maxSpeedBytes: params.maxSpeedBytes ?? null
    });
}

/**
 * Thread count and speed limit, bytes/s, 0 = unlimited, running downloads follow them at once
 */
export async function setDownloadSettings(concurrentWorkers: number, maxSpeedBytes: number): Promise<void> {
    return invoke('set_download_settings', { concurrentWorkers, maxSpeedBytes });
}

/**
 * Pauses a download
 * @param taskId: string task id
 */
export async function pauseDownload(taskId: string): Promise<void> {
    return invoke('pause_download', { taskId });
}

/**
 * Cancels a download and deletes its files
 * @param taskId: string task id
 * @param kind: TaskKind game or runtime
 * @param scope: LibraryScope library scope
 */
export async function cancelDownload(
    taskId: string,
    kind: TaskKind,
    scope: LibraryScope = getScope()
): Promise<void> {
    return invoke('cancel_download', {
        taskId,
        kind,
        storagePath: scope.basePath,
        serverUrl: scope.serverUrl,
        userId: scope.userId
    });
}

/**
 * Synchronises the game's save entries by hand, `resolutions`: decisions for entries in conflict
 */
export async function syncSavegames(
    gameId: string,
    owningGameId: string,
    jwt: string,
    resolutions: Record<string, SaveResolution> | null = null,
    scope: LibraryScope = getScope()
): Promise<SyncReport> {
    return invoke('sync_savegames', {
        ...scope,
        gameId,
        owningGameId,
        jwt,
        resolutions
    });
}

/**
 * The game's save entries as they apply with its executor, path, archive, local state, problems
 */
export async function listSaveEntries(gameId: string, scope: LibraryScope = getScope()): Promise<SaveEntryInfo[]> {
    return invoke('list_save_entries', { ...scope, gameId });
}

/**
 * Makes an older cloud version of an entry the newest again and downloads it
 */
export async function restoreSaveVersion(
    gameId: string,
    owningGameId: string,
    jwt: string,
    entryName: string,
    versionId: string,
    scope: LibraryScope = getScope()
): Promise<SyncReport> {
    return invoke('restore_save_version', { ...scope, gameId, owningGameId, jwt, entryName, versionId });
}

/**
 * Puts a cloud version of another device's archive into this entry and uploads it as this entry's newest
 */
export async function applySaveVersion(
    gameId: string,
    owningGameId: string,
    jwt: string,
    entryName: string,
    versionId: string,
    scope: LibraryScope = getScope()
): Promise<SyncReport> {
    return invoke('apply_save_version', { ...scope, gameId, owningGameId, jwt, entryName, versionId });
}

/**
 * Shows a save entry in the file manager
 * @param gameId: string game id
 * @param entryName: string entry name
 * @param scope: LibraryScope library scope
 */
export async function openSaveEntry(gameId: string, entryName: string, scope: LibraryScope = getScope()): Promise<void> {
    return invoke('open_save_entry', { ...scope, gameId, entryName });
}

/**
 * Starts a game for a remote player
 * @param params: object devices, game and session
 */
export async function startRemotePlayHost(params: {
    ourDeviceId: string;
    remoteDeviceId: string;
    gameId: string;
    sessionId: string;
    clientWidth: number;
    clientHeight: number;
    bitrateKbps?: number;
    codec?: 'jpeg' | 'h264';
    /**
     * Max, frame rate chosen by the viewer, 0 = unlimited: the game renders at it
     */
    maxFps?: number;
    jwt: string;
    serverUrl?: string;
}): Promise<{ wsPort: number }> {
    const srv = (params.serverUrl || localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER).replace(/\/$/, '');
    return invoke('start_remote_play_host', {
        serverUrl: srv,
        jwt: params.jwt,
        ourDeviceId: params.ourDeviceId,
        remoteDeviceId: params.remoteDeviceId,
        gameId: params.gameId,
        sessionId: params.sessionId,
        clientWidth: params.clientWidth,
        clientHeight: params.clientHeight,
        bitrateKbps: params.bitrateKbps ?? 6500,
        codec: params.codec ?? 'jpeg',
        maxFps: params.maxFps ?? 60
    });
}

/**
 * Starts watching a game on another device
 * @param params: object devices, game and session
 * @return Promise<{ wsPort: number }> Port of the local frame socket
 */
export async function startRemotePlayClient(params: {
    ourDeviceId: string;
    remoteDeviceId: string;
    gameId: string;
    sessionId: string;
    jwt: string;
    serverUrl?: string;
}): Promise<{ wsPort: number }> {
    const srv = (params.serverUrl || localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER).replace(/\/$/, '');
    return invoke('start_remote_play_client', {
        serverUrl: srv,
        jwt: params.jwt,
        ourDeviceId: params.ourDeviceId,
        remoteDeviceId: params.remoteDeviceId,
        gameId: params.gameId,
        sessionId: params.sessionId
    });
}

/**
 * Ends the remote play session
 */
export async function stopRemotePlaySession(): Promise<void> {
    return invoke('stop_remote_play_session');
}

/**
 * Host phase 2: once the game runs in its headless gamescope, launched for this session or still running from an
 * earlier one, captures its picture and its virtual audio output and starts sending
 */
export async function beginRemotePlayStream(sessionId: string): Promise<{ wsPort: number }> {
    return invoke('begin_remote_play_stream', { sessionId });
}

/**
 * Id and name of this device
 */
export interface DeviceIdentity {
    id: string;
    name: string;
    /**
     * Set by the user, else the host name
     */
    customName: boolean;
}

/**
 * This machine's device ID and name, kept by the client, see Rust `system::device`.
 */
export async function getDeviceIdentity(): Promise<DeviceIdentity> {
    return invoke<DeviceIdentity>('get_device_identity');
}

/**
 * Sets this machine's name, empty = the host name again
 */
export async function setDeviceName(name: string | null): Promise<DeviceIdentity> {
    return invoke<DeviceIdentity>('set_device_name', { name });
}

/**
 * Connection state of remote play
 */
export interface RemotePlayPeerDiagStatus {
    signalingConnected: boolean;
    peerKnown: boolean;
    connected: boolean;
    relayed: boolean;
    /**
     * Address of the direct, P2P link, null while connecting or over the relay
     */
    peerEndpoint: string | null;
    /**
     * Own addresses offered for P2P, `ip:port`.
     */
    ownCandidates: string[];
}

/**
 * Connection state of a peer
 * @param peerId: string peer
 * @return Promise<RemotePlayPeerDiagStatus> Status
 */
export async function getRemotePlayPeerStatus(peerId: string): Promise<RemotePlayPeerDiagStatus> {
    return invoke('get_remote_play_peer_status', { peerId });
}