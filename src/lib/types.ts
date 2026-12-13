export type TaskKind = 'game' | 'runtime';

/**
 * When a plan step runs
 */
export type StepPhase =
    | 'ON_RUNTIME_INSTALL'
    | 'ON_GAME_INSTALL'
    | 'ON_GAME_START'
    | 'ON_MULTIPLAYER_LOBBY_CHANGE'
    | 'ON_GAME_CLOSE'
    | 'ON_GAME_UNINSTALL'
    | 'ON_RUNTIME_UNINSTALL';

/**
 * Kind of a plan step
 */
export type StepType =
    | 'CREATE_DIRECTORY'
    | 'DELETE_DIRECTORY'
    | 'EXECUTE_COMMAND'
    | 'INSTALL_REDISTRIBUTABLE'
    | 'UNPACK_ARCHIVE'
    | 'CREATE_TEXT_FILE';

/**
 * When a step runs, depending on the player's connected Fream lobby
 */
export type RunOn = 'ALWAYS' | 'IN_LOBBY' | 'NO_LOBBY' | 'LOBBY_HOST' | 'LOBBY_GUEST';

/**
 * Step of an execution plan
 */
export interface ExecutionStep {
    phase: StepPhase;
    type: StepType;
    commandOrPath: string;
    workingDirectory?: string | null;
    content?: string | null;
    /**
     * Missing = ALWAYS
     */
    runOn?: RunOn;
    /**
     * EXECUTE_COMMAND in ON_GAME_START: started next to the game, ended with it
     */
    background?: boolean;
}

/**
 * How a game is installed and started
 */
export interface ExecutionPlan {
    environmentVariables: Record<string, string>;
    steps: ExecutionStep[];
    /**
     * A prefix folder per game, {PREFIX_PATH}, missing = true
     */
    usesPrefix?: boolean;
    /**
     * Placeholders the plan defines, name -> value with placeholders
     */
    pathVariables?: Record<string, string>;
    saveEntries?: SaveEntry[];
    saveEntriesMode?: SaveEntriesMode;
}


export type SaveBinding = 'GAME' | 'GROUP' | 'GLOBAL';
export type SaveEntryKind = 'DIRECTORY' | 'FILE';
export type SaveEntriesMode = 'MERGE' | 'REPLACE';

/**
 * A save entry of a game or execution plan
 */
export interface SaveEntry {
    name: string;
    path: string;
    kind?: SaveEntryKind;
    binding?: SaveBinding;
    shareKey?: string | null;
    perDevice?: boolean;
}

/**
 * Where a save version belongs
 */
export interface SaveSlot {
    binding: SaveBinding;
    shareKey: string | null;
    entryName: string;
    deviceId: string | null;
}

/**
 * Why an entry cannot be synchronised, Rust `SaveEntryError`.
 */
export type SaveEntryError =
    | { code: 'unknownPlaceholder'; placeholder: string }
    | { code: 'prefixDisabled'; placeholder: string }
    | { code: 'notAbsolute'; path: string }
    | { code: 'parentSegment'; path: string }
    | { code: 'outsideRoots'; path: string }
    | { code: 'isRoot'; path: string }
    | { code: 'overlap'; other: string }
    | { code: 'needsExecutor' }
    | { code: 'missingShareKey' };

/**
 * Save entry with its local path
 */
export interface ResolvedSaveEntry {
    name: string;
    source: 'game' | 'plan';
    kind: SaveEntryKind;
    binding: SaveBinding;
    shareKey: string | null;
    perDevice: boolean;
    template: string;
    path: string | null;
    slot: SaveSlot | null;
    error: SaveEntryError | null;
}

/**
 * An entry on the game page, `list_save_entries`.
 */
export interface SaveEntryInfo extends ResolvedSaveEntry {
    slotKey: string | null;
    conflictPending: boolean;
    lastSyncHash: string | null;
    localHash: string | null;
}

export type SaveResolution = 'local' | 'cloud' | 'skip';

/**
 * Sync result of an entry
 */
export type EntrySyncStatus =
    | { status: 'upToDate' }
    | { status: 'uploaded' }
    | { status: 'downloaded' }
    | { status: 'skipped' }
    | {
    status: 'conflict';
    localHash: string;
    remoteHash: string;
    remoteModified: string;
    remoteDeviceName: string | null;
    pending: boolean;
}
    | { status: 'invalid'; error: SaveEntryError }
    | { status: 'error'; message: string };

/**
 * Sync result with the entry
 */
export interface EntrySyncResult {
    entry: ResolvedSaveEntry;
    status: EntrySyncStatus;
}

/**
 * Sync results of a game
 */
export interface SyncReport {
    entries: EntrySyncResult[];
}

/**
 * A version of a cloud archive, backend `SaveGameResponse`.
 */
export interface CloudSaveVersion {
    saveGameUUID: string;
    binding: SaveBinding;
    owningGameUUID: string | null;
    shareKey: string | null;
    entryName: string;
    slotDeviceId: string | null;
    kind: SaveEntryKind;
    modified: string;
    checksum: string | null;
    checksumType: string | null;
    deviceId: string | null;
    deviceName: string | null;
}

/**
 * Executor with its plan
 */
export interface GameExecutor {
    id: string;
    name: string;
    operatorName: string;
    operatorType: 'NativeOperator' | 'CompatibilityRuntimeOperator' | string;
    /**
     * System of the client the executor runs on, LINUX, WINDOWS, MAC_OS, CUSTOM
     */
    hostOs: string;
    /**
     * Game platforms the executor suits, a hint
     */
    platformIds?: string[];
    tag?: string;
    runtimeIds?: string[];
    runtimeNames?: string[];
    executionPlan?: ExecutionPlan | null;
    isLocalOverride?: boolean;
    /** Runtimes still to download or to set up for this executor, filled by the client */
    runtimesToSetUp?: string[];
}

/**
 * Local state of a game
 */
export interface GameConfig {
    installed: boolean;
    exe_path: string | null;
    save_entries?: SaveEntry[];
    owning_game_id?: string | null;
    executor_id: string | null;
    start_options: string | null;
    isolate_network?: boolean;
    installed_at: number | null;
    last_played: number | null;
    playtime_seconds: number;
}

/**
 * Installed runtime
 */
export interface RuntimeConfig {
    name: string;
    kind: string;
    version: string;
    download_url: string;
    installed_at: number | null;
}

/**
 * Runtime a game still needs
 */
export interface MissingRuntimeInfo {
    runtimeId: string;
    name: string;
    kind: string;
    version: string;
    downloadUrl: string | null;
    archiveType: string | null;
}

/**
 * Why a step of an execution plan failed, Rust `library::execution::PlanErrorDetail`.
 */
export type PlanErrorDetail =
    | { code: 'unknownPlaceholder'; placeholder: string; suggestions: string[] }
    | { code: 'prefixDisabled'; placeholder: string }
    | { code: 'runtimeIndexOutOfRange'; placeholder: string; index: number; count: number }
    | { code: 'programNotFound'; path: string }
    | { code: 'runtimeIncomplete'; runtimeId: string; path: string }
    | { code: 'commandFailed'; program: string; exitCode: number | null; stderr: string }
    | { code: 'io'; path: string; message: string }
    | { code: 'noGameStep' };

/**
 * Error of a plan step
 */
export interface PlanError {
    phase: StepPhase;
    /**
     * 1-based position within the phase, null for an environment variable
     */
    step: number | null;
    stepType: string | null;
    field: 'command' | 'workingDirectory' | 'content' | 'envVar';
    envVar: string | null;
    template: string;
    detail: PlanErrorDetail;
}

/**
 * Why a game cannot start
 */
export type LaunchError =
    | { reason: 'notInstalled' }
    | { reason: 'alreadyRunning' }
    | { reason: 'missingExePath' }
    | { reason: 'missingExecutor' }
    | { reason: 'exeNotFound'; path: string }
    | {
    reason: 'runtimeMissing';
    executorId: string;
    missingRuntimes: MissingRuntimeInfo[];
}
    | { reason: 'executorBroken'; executorId: string; message?: string }
    | { reason: 'planFailed'; executorId: string; executorName: string; error: PlanError }
    | { reason: 'saveConflict'; conflicts: EntrySyncResult[] }
    | { reason: 'failed'; message: string };

/**
 * A chat / comment message, backend `MessageInterface`, text or media
 */
export interface MessageInterface {
    '@class'?: string;
    senderId: string;
    timestamp: string;
    content?: string | null;
    mediaId?: string | null;
    mimeType?: string | null;
}

/**
 * Backend `CommentResponseDto`.
 */
export interface CommentResponseDto {
    commentUUID: string;
    writerUUID: string;
    deleteAble: boolean;
    message: MessageInterface;
    createdAt: string;
    mimeType?: string | null;
}

/**
 * Id of a game at a provider
 */
export interface ProviderIdentifier {
    providerName: string;
    externalId: string;
}

/**
 * A game of `/api/gm/games`, backend `GameAdminService.buildGameDataMap`, `id` added by the client
 */
export interface GameData {
    id: string;
    title: string;
    description: string;
    releaseYear: string | number;
    rating?: number | null;
    libraryName?: string;
    libraryUUID?: string;
    gameExecutors: Record<string, GameExecutor>;
    mntPath: string;
    mntSize?: string;
    coverMediaId: string | null;
    bannerMediaId: string | null;
    logoMediaId?: string | null;
    screenshotMediaIds?: string[];
    trailerMediaIds?: string[];
    identified: boolean;
    providerIdentifiers?: ProviderIdentifier[];
    /**
     * Comma separated genre names
     */
    genres: string;
    saveEntries?: SaveEntry[];
    execPath?: string | null;
    /**
     * Platform the game runs on natively, Windows, a console, null when not set
     */
    platformId?: string | null;
    platformName?: string | null;
    /**
     * Older backends
     */
    coverID?: string | null;
    bannerID?: string | null;
}

/**
 * Backend `UserOwningGame`, `/api/gm/games/owned`.
 */
export interface UserOwningGame {
    userUUID: string;
    gameUUID: string;
    owningGameUUID: string;
}

/**
 * Friend id and name
 */
export interface FriendInfo {
    friendUUID: string;
    since: string;
}

/**
 * Game the user owns
 */
export interface OwnedGame {
    gameUUID: string;
    playtimeMinutes: string;
    lastPlayed: string | null;
    boughtDateTime: string;
    playing?: boolean;
}

/**
 * `/api/profile/me` and `/api/profile/{uuid}`, backend `ProfileController`.
 */
export interface UserProfile {
    uuid: string;
    username: string;
    description: string;
    profilePictureId?: string;
    friends: FriendInfo[];
    ownedGames: OwnedGame[];
    commentCount?: number;
    online?: boolean;
    incomingFriendRequests?: string[];
    outgoingFriendRequests?: string[];
    isAlreadyMyFriend?: boolean;
    isAlreadyRequested?: boolean;
    myProfile?: boolean;
}


/**
 * `library::config::VerifyReport`.
 */
export interface VerifyReport {
    games_reset: string[];
    /**
     * Game folders copied in by hand: now shown as installed
     */
    games_found: string[];
    runtimes_removed: string[];
}

/**
 * `library::storage::ResumableDownload`.
 */
export interface ResumableDownload {
    id: string;
    kind: TaskKind;
    title: string;
    progress: number;
    chunks_done: number;
    total_chunks: number;
    downloaded_mb: number;
    total_mb: number;
    download_url: string | null;
    archive_type: string | null;
    runtime_kind: string | null;
    runtime_version: string | null;
    import_source: string | null;
    import_delete: boolean;
}

/**
 * `library::run::LaunchInfo`.
 */
export interface LaunchInfo {
    gameId: string;
    pid: number;
    executorId: string | null;
    prefixCreated: boolean;
}

/**
 * `library::run::Readiness`.
 */
export interface Readiness {
    ready: boolean;
    running: boolean;
    issue: LaunchError | null;
}
