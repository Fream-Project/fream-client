<script lang="ts">
    import { knownYear, displayYear } from '#lib/releaseYear.ts';
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import PluginSlot from '#lib/components/plugins/PluginSlot.svelte';
    import { can } from '#lib/stores/permissionStore.ts';
    import { codecForNewSession, loadMaxFpsPref } from '#lib/stream/codecPrefs.ts';
    import { LOCAL_PREVIEW_ID } from '#lib/api/multiplayer.ts';
    import { translateBackendError } from '#lib/backendError.ts';
    import { formatPlanError } from '#lib/planError.ts';
    import '#lib/styles/game-detail.css';
    import '#lib/styles/grid-filters.css';
    import CommentsSection from '#lib/components/CommentsSection.svelte';
    import { page } from '$app/state';
    import { onMount, tick, onDestroy } from 'svelte';
    import { invoke } from '@tauri-apps/api/core';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import { open } from '@tauri-apps/plugin-dialog';
    import { WebviewWindow } from '@tauri-apps/api/webviewWindow';
    import { currentMonitor } from '@tauri-apps/api/window';
    import { t } from '#lib/i18n-helper.ts';
    import { showAlert } from '#lib/dialogs.ts';
    import { downloadStore } from '#lib/stores/downloadStore.ts';
    import { checkImportSource, type ImportCheck } from '#lib/tauri/library.ts';
    import { STORAGE_PATH_KEY, USER_ID_KEY, ACTIVE_SERVER_KEY, isScopeReady } from '#lib/tauri/scope.ts';
    import { goto } from '$app/navigation';
    import {
        installedGames,
        installedRuntimes,
        localExecutors,
        markUninstalled,
        refreshLibrary,
        runningGameIds,
        hostedRemotePlay
    } from '#lib/stores/libraryStore.ts';
    import {
        checkGameReadiness,
        getGameConfig,
        stopGame,
        uninstallGame,
        updateGameConfig,
        syncSavegames,
        startRemotePlayClient,
        stopRemotePlaySession
    } from '#lib/tauri/library.ts';

    import {
        fetchAllGames,
        fetchOwnedGames,
        fetchAllExecutors,
        getCoverUrl,
        getBannerUrl,
        fetchCurrentUserId
    } from '#lib/api.ts';
    import { getAuthorizedMediaUrl } from '#lib/media.ts';
    import type { GameConfig, LaunchError, GameData, GameExecutor, SyncReport, EntrySyncResult, SaveResolution } from '#lib/types.ts';
    import SaveManager from '#lib/components/SaveManager.svelte';
    import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
    import { platformOptions, matchesPlatforms } from '#lib/platformFilter.ts';
    import SaveConflictDialog from '#lib/components/SaveConflictDialog.svelte';
    import { askInThisWindow, launchWithSaveDecisions, LaunchCancelled } from '#lib/saveConflicts.ts';

    import {
        librarySearchTerm as sidebarSearchTerm,
        librarySelectedGenres as sidebarSelectedGenres,
        libraryYearQuery as sidebarYearQuery,
        librarySelectedPlatforms as sidebarSelectedPlatforms,
        librarySortBy as sidebarSortBy,
        librarySortOrder as sidebarSortOrder,
        showLibraryFilters as showSidebarFilters,
        libraryOpenDropdown as sidebarOpenDropdown,
        cachedOwnedGamesList,
        cachedSidebarAvailableGenres
    } from '#lib/stores/libraryFilterStore.ts';

    import {
        otherAccountDevices,
        sendRemoteDeviceCommand,
        ensureLocalDevice,
        generateUuidV4,
        type OnlineDeviceInfo
    } from '#lib/api/devices.ts';

    let currentGameId = $state("");
    let game = $state<GameData | null>(null);
    let owningGameId = $state("");
    let isOwned = $state(false);

    let gameLoading = $state(true);
    let errorMsg = $state("");
    let confirmingUninstall = $state(false);

    let userId = $state("");
    let jwtToken = $state("");
    let basePath = $state("");
    let serverUrl = $state("");

    let gameConfig = $state<GameConfig>(emptyConfig());
    let savingConfig = $state(false);
    let configMessage = $state("");

    let isSyncing = $state(false);
    /**
     * Last sync result of the game's save entries, manual, before the start, after the end
     */
    let lastSaveReport = $state<SyncReport | null>(null);
    let manualConflicts = $state<EntrySyncResult[] | null>(null);
    const syncResultMsg = $derived(saveSummary(lastSaveReport));

    let launching = $state(false);
    let launchMessage = $state("");
    let launchError = $state("");
    let configWarning = $state("");
    let awaitingRuntimeIds = $state<string[]>([]);
    const retriedRuntimes = new Set<string>();

    let unlistenSystem: UnlistenFn | null = null;
    let unlistenSaveReport: UnlistenFn | null = null;

    let isSystemCompatible = $state(false);
    let allSupportedOS = $state<string[]>([]);

    let showManageMenu = $state(false);
    let showRemoteDropdown = $state(false);
    let showInfo = $state(false);
    let showSettings = $state(false);

    let allServerExecutors = $state<Record<string, GameExecutor>>({});

    // Launch target selection: 'auto' | 'local' | '<deviceId>'
    let selectedTargetMode = $state<string>('auto');
    let remotePlayPromptDevice = $state<OnlineDeviceInfo | null>(null);
    let startingRemotePlay = $state(false);

    /**
     * Physical resolution of the monitor this window is on, fallback: logical size x devicePixelRatio
     * @return Promise<[number, number]>
     */
    async function physicalScreenSize(): Promise<[number, number]> {
        try {
            const m = await currentMonitor();
            if (m && m.size.width >= 640 && m.size.height >= 360) return [m.size.width, m.size.height];
        } catch {}
        const dpr = window.devicePixelRatio || 1;
        return [
            Math.round((window.screen?.width || 1280) * dpr),
            Math.round((window.screen?.height || 800) * dpr),
        ];
    }

    /**
     * Executor has all local parts
     * @param exec: GameExecutor executor
     * @return boolean true if ready
     */
    function isExecutorReadyLocally(exec: GameExecutor): boolean {
        if (exec.operatorType === 'NativeOperator') return true;
        const rIds = exec.runtimeIds ?? [];
        if (rIds.length === 0) return true;
        return rIds.every(rId => Boolean($installedRuntimes[rId]));
    }

    /**
     * Subtitle of an executor
     * @param exec: GameExecutor executor
     * @return string Text
     */
    function formatExecutorSubtitle(exec: GameExecutor): string {
        if (exec.runtimeNames && exec.runtimeNames.length > 0) {
            return `- ${exec.runtimeNames.join(' + ')}`;
        }
        return `(${exec.operatorName || $t('executors.type_native')})`;
    }

    let gameLinuxExecutors = $derived(
        game?.gameExecutors
            ? Object.entries(game.gameExecutors)
                .map(([execId, exec]) => ({ ...exec, id: exec.id || execId }))
                .filter(exec => exec.hostOs?.toUpperCase() === 'LINUX')
            : []
    );

    let otherLinuxExecutors = $derived.by(() => {
        const usedIds = new Set(gameLinuxExecutors.map(e => e.id));
        const result: GameExecutor[] = [];
        const merged = { ...allServerExecutors, ...$localExecutors };

        for (const [execId, exec] of Object.entries(merged)) {
            const id = exec.id || execId;
            if (exec.hostOs?.toUpperCase() !== 'LINUX' || usedIds.has(id)) continue;
            usedIds.add(id);
            result.push({ ...exec, id });
        }
        return result;
    });

    let menuElement = $state<HTMLElement | null>(null);
    let menuOffsetStyle = $state("");

    let isUninstalling = $state(false);

    let hasWindows = $state(false);
    let hasMac = $state(false);
    let hasLinux = $state(false);

    let hasAnyOS = $derived(hasWindows || hasMac || hasLinux);
    let logoMediaId = $derived(game?.logoMediaId || null);
    let logoUrl = $derived(logoMediaId ? getAuthorizedMediaUrl(logoMediaId) : null);

    let isInstalled = $derived(Boolean($installedGames[currentGameId]?.installed));
    let isRunning = $derived($runningGameIds.includes(currentGameId));
    /**
     * This device streams this game to another device right now, Remote Play host
     */
    let hostingHere = $derived($hostedRemotePlay?.gameId === currentGameId);
    /**
     * The split button has a dropdown: other devices to stream from/to, or the own stream to watch
     */
    let hasDropdown = $derived($otherAccountDevices.length > 0 || hostingHere);

    let currentDownload = $derived($downloadStore.find(d => d.id === currentGameId));
    let isDownloading = $derived(currentDownload !== undefined && ['active', 'queued', 'paused'].includes(currentDownload.status));
    /**
     * Why the last install could not start, no right, no storage folder, cleared on the next try
     */
    let installError = $state("");
    /**
     * Install failed because no storage folder is chosen: the alert links to the settings
     */
    let storageMissing = $state(false);
    let alertsEl: HTMLElement | undefined = $state();
    /**
     * The download of this game failed to start, status error or stopped for good, paused with a reason
     */
    let downloadFailure = $derived(
        currentDownload?.error && (currentDownload.status === 'error' || currentDownload.status === 'paused')
            ? describeDownloadError(currentDownload.error)
            : ""
    );

    /**
     * A refused download, HTTP 403 from the server means a missing right, everything else is shown as it came
     * @param error: string
     * @return string
     */
    function describeDownloadError(error: string): string {
        if (/\bHTTP 403\b|PERMISSION_DENIED/.test(error)) return $t('game_page.no_download_permission');
        return $t('game_page.download_failed', { values: { error } });
    }
    let gameSizeGB = $derived(game?.mntSize ? (parseFloat(game.mntSize) / 1024).toFixed(2) : "0.00");
    let totalPlaytimeSeconds = $derived($installedGames[currentGameId]?.playtime_seconds || gameConfig.playtime_seconds || 0);

    // Resolve active remote device if selected or if game is only installed on a remote PC
    let activeRemoteDevice = $derived.by(() => {
        const devs = $otherAccountDevices;
        if (devs.length === 0) return null;
        if (selectedTargetMode !== 'auto' && selectedTargetMode !== 'local') {
            return devs.find(d => d.deviceId === selectedTargetMode) || null;
        }
        if (selectedTargetMode === 'auto' && !isInstalled) {
            return devs.find(d => d.runningGameId === currentGameId)
                || devs.find(d => d.installedGameIds?.includes(currentGameId))
                || null;
        }
        return null;
    });

    let sidebarPlatforms = $derived(platformOptions($cachedOwnedGamesList));

    let sidebarFilteredGames = $derived(
        $cachedOwnedGamesList
            .filter(g => {
                const matchesSearch = $sidebarSearchTerm === "" ||
                    g.title.toLowerCase().includes($sidebarSearchTerm.toLowerCase()) ||
                    (g.genres && g.genres.toLowerCase().includes($sidebarSearchTerm.toLowerCase()));

                const gameGenres = g.genres ? g.genres.split(',').map(gen => gen.trim()) : [];
                const matchesGenres = $sidebarSelectedGenres.length === 0 ||
                    $sidebarSelectedGenres.every(gen => gameGenres.includes(gen));

                const matchesYear = $sidebarYearQuery === "" ||
                    (g.releaseYear && g.releaseYear.toString().includes($sidebarYearQuery));

                return matchesSearch && matchesGenres && matchesYear && matchesPlatforms(g, $sidebarSelectedPlatforms);
            })
            .sort((a, b) => {
                let res = 0;
                if ($sidebarSortBy === 'title') {
                    res = a.title.localeCompare(b.title);
                } else if ($sidebarSortBy === 'year') {
                    res = (Number(a.releaseYear) || 0) - (Number(b.releaseYear) || 0);
                } else if ($sidebarSortBy === 'playtime') {
                    res = getPlaytimeSeconds(a.id) - getPlaytimeSeconds(b.id);
                }
                return $sidebarSortOrder === 'desc' ? -res : res;
            })
    );

    $effect(() => {
        if (page.params.id && page.params.id !== currentGameId) {
            currentGameId = page.params.id;
            selectedTargetMode = 'auto';
            lastSaveReport = null;
            void loadGameData(currentGameId);
        }
    });


    $effect(() => {
        if (awaitingRuntimeIds.length > 0) {
            const allCompleted = awaitingRuntimeIds.every(rId => {
                const item = $downloadStore.find(d => d.id === rId);
                return item?.status === 'completed' || Boolean($installedRuntimes[rId]);
            });
            if (allCompleted) {
                awaitingRuntimeIds = [];
                void handlePlay();
            }
        }
    });

    let showSaveGameManager = $state(false);

    let isReinitializing = $state(false);

    let showImportDialog = $state(false);
    let importDir = $state('');
    let importCheck = $state<ImportCheck | null>(null);
    let importCheckError = $state('');
    let importDelete = $state(false);
    let importChecking = $state(false);

    /**
     * Opens the import dialog
     */
    function openImportDialog() {
        showImportDialog = true;
        importDir = '';
        importCheck = null;
        importCheckError = '';
        importDelete = false;
    }

    /**
     * Picks and checks an import folder
     */
    async function chooseImportFolder() {
        const selected = await open({ directory: true, multiple: false, title: $t('game_page.import_title') });
        if (!selected || Array.isArray(selected)) return;
        importDir = selected;
        importCheck = null;
        importCheckError = '';
        importChecking = true;
        try {
            importCheck = await checkImportSource(selected);
        } catch {
            importCheckError = $t('game_page.import_no_manifest');
        } finally {
            importChecking = false;
        }
    }

    /**
     * Queues the import
     */
    function startImport() {
        if (!game || !importDir || !importCheck || importCheck.missing > 0) return;
        try {
            downloadStore.enqueueImport({
                id: game.id,
                title: game.title,
                coverID: game.coverID || game.coverMediaId || null,
                bannerID: game.bannerID || game.bannerMediaId || null,
                totalMB: parseFloat(game.mntSize || "0") || importCheck.totalMb,
                sourceDir: importDir,
                deleteChunks: importDelete
            });
            showImportDialog = false;
        } catch (err: any) {
            importCheckError = $t('error.download_starting') + err.toString();
        }
    }

    onMount(async () => {
        try {
            userId = await fetchCurrentUserId();
        } catch {
            userId = localStorage.getItem(USER_ID_KEY) || "";
        }

        jwtToken = localStorage.getItem('authToken') || "";
        serverUrl = localStorage.getItem(ACTIVE_SERVER_KEY) || "";
        basePath = localStorage.getItem(STORAGE_PATH_KEY) || "";

        await loadSidebarLibrary();

        unlistenSystem = await listen('fream://system-event', () => {
            if (currentGameId) {
                void refreshLibrary();
            }
        });
        // Saves synchronised by the client itself, before the start, after the end
        unlistenSaveReport = await listen<{ gameId: string; report: SyncReport }>('save-sync-report', (e) => {
            if (e.payload.gameId === currentGameId) lastSaveReport = e.payload.report;
        });
    });

    onDestroy(() => {
        window.removeEventListener('resize', updateMenuPosition);
        if (unlistenSystem) unlistenSystem();
        if (unlistenSaveReport) unlistenSaveReport();
    });

    /**
     * The list on the left, the cached list is used as long as it has the opened game: a game just added in the
     * catalog, "In deiner Bibliothek" was missing from the list until the library page loaded it again
     */
    async function loadSidebarLibrary() {
        const openedId = page.params.id;
        if ($cachedOwnedGamesList.some(g => g.id === openedId)) return;

        try {
            const [allGames, ownedGames] = await Promise.all([fetchAllGames(), fetchOwnedGames()]);
            const ownedUUIDs = new Set(ownedGames.map(o => o.gameUUID));

            const list = allGames
                .filter(g => ownedUUIDs.has(g.id))
                .sort((a, b) => a.title.localeCompare(b.title));
            cachedOwnedGamesList.set(list);

            const genreSet = new Set<string>();
            list.forEach(g => {
                if (g.genres) g.genres.split(',').forEach(genre => genreSet.add(genre.trim()));
            });
            cachedSidebarAvailableGenres.set(Array.from(genreSet).sort());
        } catch (err) {
            console.warn("Could not load sidebar games list:", err);
        }
    }

    /**
     * Filters the library by a genre
     * @param genre: string genre
     */
    function clickGenreTag(genre: string) {
        showSidebarFilters.set(true);
        sidebarSelectedGenres.update(list => {
            if (list.includes(genre)) {
                return list.filter(g => g !== genre);
            } else {
                return [...list, genre];
            }
        });
    }

    /**
     * Filters the library by a year
     * @param year: number | string year
     */
    function clickYearTag(year: number | string) {
        const yearStr = String(year);
        showSidebarFilters.set(true);
        sidebarYearQuery.update(current => current === yearStr ? "" : yearStr);
    }

    /**
     * Toggles a platform filter
     * @param id: string platform id
     */
    function togglePlatformFilter(id: string) {
        showSidebarFilters.set(true);
        sidebarSelectedPlatforms.update(list => list.includes(id) ? list.filter(p => p !== id) : [...list, id]);
    }

    /**
     * Toggles a genre filter
     * @param genre: string genre
     */
    function toggleSidebarGenreFilter(genre: string) {
        sidebarSelectedGenres.update(list => {
            if (list.includes(genre)) {
                return list.filter(g => g !== genre);
            } else {
                return [...list, genre];
            }
        });
    }

    /**
     * Closes all dropdowns
     */
    function closeAllDropdowns() {
        sidebarOpenDropdown.set(null);
        showRemoteDropdown = false;
        if (showManageMenu) {
            showManageMenu = false;
            window.removeEventListener('resize', updateMenuPosition);
            menuOffsetStyle = "";
        }
    }

    /**
     * Opens or closes the manage menu
     */
    async function toggleManageMenu() {
        showRemoteDropdown = false;
        showManageMenu = !showManageMenu;
        if (showManageMenu) {
            await tick();
            updateMenuPosition();
            window.addEventListener('resize', updateMenuPosition);
        } else {
            window.removeEventListener('resize', updateMenuPosition);
            menuOffsetStyle = "";
        }
    }

    /**
     * Places the manage menu below its button
     */
    function updateMenuPosition() {
        if (!showManageMenu || !menuElement) return;
        menuOffsetStyle = "";
        requestAnimationFrame(() => {
            if (!menuElement) return;
            const rect = menuElement.getBoundingClientRect();
            const margin = 20;
            if (rect.right > window.innerWidth - margin) {
                const overflow = rect.right - (window.innerWidth - margin);
                menuOffsetStyle = `left: -${overflow}px;`;
            } else {
                menuOffsetStyle = "";
            }
        });
    }

    /**
     * Loads game, config and readiness
     * @param id: string game id
     */
    async function loadGameData(id: string) {
        gameLoading = true;
        errorMsg = "";
        installError = "";
        showManageMenu = false;
        showRemoteDropdown = false;
        showInfo = false;
        showSettings = false;

        try {
            const [allGames, ownedGames, fetchedExecutors] = await Promise.all([
                fetchAllGames(),
                fetchOwnedGames(),
                fetchAllExecutors().catch(() => ({} as Record<string, GameExecutor>))
            ]);

            const combinedExecutors: Record<string, GameExecutor> = { ...fetchedExecutors };
            for (const g of allGames) {
                if (g.gameExecutors) {
                    for (const [eId, ex] of Object.entries(g.gameExecutors)) {
                        if (!combinedExecutors[eId]) combinedExecutors[eId] = { ...ex, id: ex.id || eId };
                    }
                }
            }
            allServerExecutors = combinedExecutors;

            game = allGames.find(g => g.id === id) || null;
            if (!game) {
                errorMsg = $t('error.game_not_found');
                return;
            }

            const ownership = ownedGames.find(og => og.gameUUID === id);
            if (!ownership) {
                errorMsg = $t('error.not_owned_game');
                return;
            }
            owningGameId = ownership.owningGameUUID;
            isOwned = true;

            checkCompatibility(game);
            await loadConfig(game);

            if (isInstalled && owningGameId) {
                // Only the status, a conflict is shown when the player clicks it
                void handleManualSync(null, false);
            }
        } catch (err) {
            console.error("Error loading library game data:", err);
            errorMsg = $t('error.connection_error');
        } finally {
            gameLoading = false;
        }
    }

    /**
     * Reloads what is missing to start
     */
    async function refreshReadiness() {
        configWarning = "";
        if (!$installedGames[currentGameId]?.installed) return;

        try {
            const readiness = await checkGameReadiness(currentGameId, jwtToken);
            const issue = readiness.issue;
            if (!issue) return;

            if (issue.reason === 'missingExePath') {
                configWarning = $t('run.error_missing_exe_path');
            } else if (issue.reason === 'exeNotFound') {
                configWarning = $t('run.error_exe_not_found', { values: { path: issue.path } });
            } else if (issue.reason === 'missingExecutor') {
                configWarning = $t('run.error_missing_executor');
            }
        } catch (err) {
            console.warn("Readiness check failed:", err);
        }
    }

    /**
     * Executor to preselect
     * @param gameData: GameData game
     * @return string | null Executor id, null if none
     */
    function selectDefaultExecutorId(gameData: GameData): string | null {
        if (!gameData.gameExecutors) return null;
        const linuxExecs = Object.entries(gameData.gameExecutors)
            .map(([id, ex]) => ({ ...ex, id: ex.id || id }))
            .filter(e => e.hostOs?.toUpperCase() === 'LINUX');

        if (linuxExecs.length === 0) return null;

        for (const exec of linuxExecs) {
            if (isExecutorReadyLocally(exec)) {
                return exec.id;
            }
        }

        return linuxExecs[0].id;
    }

    /**
     * Loads the local config
     * @param gameData: GameData game
     */
    async function loadConfig(gameData: GameData) {
        try {
            const loadedConfig = await getGameConfig(currentGameId);
            gameConfig = {
                ...emptyConfig(),
                ...loadedConfig
            };
        } catch (err) {
            console.warn("Could not load game config:", err);
            gameConfig = emptyConfig();
        }

        let needsAutoSave = false;

        if (!gameConfig.exe_path && gameData.execPath) {
            gameConfig.exe_path = gameData.execPath;
            needsAutoSave = true;
        }

        if (!gameConfig.executor_id) {
            const defExecId = selectDefaultExecutorId(gameData);
            if (defExecId) {
                gameConfig.executor_id = defExecId;
                needsAutoSave = true;
            }
        }

        if (needsAutoSave) {
            try {
                await updateGameConfig(currentGameId, gameConfig);
            } catch (err) {
                console.error("Failed to auto-save game config defaults:", err);
            }
        }

        await refreshReadiness();
    }

    /**
     * Shows a launch error or its dialog
     * @param error: LaunchError error
     */
    async function handleLaunchError(error: LaunchError) {
        launchMessage = "";
        if (!error || typeof error !== 'object' || !('reason' in error)) {
            launchError = String(error);
            return;
        }

        switch (error.reason) {
            case 'runtimeMissing': {
                const missingList = error.missingRuntimes ?? [];
                if (
                    missingList.length === 0 ||
                    // archiveType "" = a file without extension, e.g. a single binary, only null means no file
                    missingList.some(m => !m.downloadUrl || m.archiveType == null || retriedRuntimes.has(m.runtimeId))
                ) {
                    const names = missingList.map(m => m.name || m.version).join(', ') || error.executorId;
                    launchError = $t('run.runtime_unavailable', { values: { version: names } });
                    return;
                }

                try {
                    const queuedIds: string[] = [];
                    const names: string[] = [];

                    for (const missing of missingList) {
                        retriedRuntimes.add(missing.runtimeId);
                        queuedIds.push(missing.runtimeId);
                        names.push(missing.name || missing.version);

                        downloadStore.enqueueRuntime({
                            runtimeId: missing.runtimeId,
                            runtimeName: missing.name || missing.version,
                            runtimeKind: missing.kind,
                            version: missing.version,
                            title: `${missing.name || missing.kind.toUpperCase()} (${missing.version})`,
                            downloadUrl: missing.downloadUrl!,
                            archiveType: missing.archiveType ?? ''
                        });
                    }

                    awaitingRuntimeIds = queuedIds;
                    launchMessage = $t('run.installing_runtime', { values: { version: names.join(' + ') } });
                } catch (enqueueError: any) {
                    launchError = enqueueError.toString();
                }
                return;
            }
            case 'missingExePath':
                launchError = $t('run.error_missing_exe_path');
                return;
            case 'exeNotFound':
                launchError = $t('run.error_exe_not_found', { values: { path: error.path } });
                return;
            case 'planFailed':
                launchError = formatPlanError(error.executorName || error.executorId, error.error);
                return;
            case 'executorBroken':
                launchError = $t('run.error_executor_broken', { values: { executor: error.executorId } });
                return;
            case 'notInstalled':
                launchError = $t('run.error_not_installed');
                return;
            case 'alreadyRunning':
                launchError = $t('run.error_already_running');
                return;
            case 'missingExecutor':
                launchError = $t('run.error_missing_executor');
                return;
            default:
                launchError = 'message' in error ? error.message : $t('run.error_generic');
        }
    }

    /**
     * Config of a game not installed
     * @return GameConfig Config
     */
    function emptyConfig(): GameConfig {
        return {
            installed: false,
            exe_path: null,
            executor_id: null,
            start_options: null,
            isolate_network: false,
            installed_at: null,
            last_played: null,
            playtime_seconds: 0
        };
    }

    /**
     * Checks if the game runs on this device
     * @param gameData: GameData game
     */
    function checkCompatibility(gameData: GameData) {
        if (!gameData.gameExecutors || Object.keys(gameData.gameExecutors).length === 0) return;
        const userAgent = window.navigator.userAgent.toLowerCase();
        let currentOS = "unknown";
        if (userAgent.includes("linux")) currentOS = "linux";
        else if (userAgent.includes("mac")) currentOS = "macos";
        else if (userAgent.includes("win")) currentOS = "windows";

        const executors = Object.values(gameData.gameExecutors);
        allSupportedOS = executors.map(e => (e.hostOs || e.name || '').toLowerCase());

        isSystemCompatible = executors.some(e =>
            e.hostOs?.toLowerCase().replace('_', '').includes(currentOS)
        );

        hasWindows = allSupportedOS.some(os => os.includes('windows'));
        hasMac = allSupportedOS.some(os => os.includes('mac'));
        hasLinux = allSupportedOS.some(os => os.includes('linux'));
    }

    /**
     * Queues the download
     */
    function handleInstall() {
        if (!game) return;
        showRemoteDropdown = false;
        installError = "";
        storageMissing = false;
        if (!$can('game.download')) {
            showInstallError($t('game_page.no_download_permission'));
            return;
        }
        if (!isScopeReady()) {
            storageMissing = true;
            showInstallError($t('error.storage_not_set'));
            return;
        }
        try {
            downloadStore.enqueueGame({
                id: game.id,
                title: game.title,
                coverID: game.coverID || game.coverMediaId || null,
                bannerID: game.bannerID || game.bannerMediaId || null,
                totalMB: parseFloat(game.mntSize || "0")
            });
        } catch (err: any) {
            console.error(err);
            showInstallError($t('error.download_starting') + (err?.message ?? String(err)));
        }
    }

    /**
     * Helper Method: Shows an install error and scrolls it into view, it sits below the buttons
     * @param message: string error text
     */
    function showInstallError(message: string) {
        installError = message;
        void tick().then(() => alertsEl?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }));
    }

    /**
     * Asks whether the game should be deleted, see `handleUninstall`
     */
    function askUninstall() {
        showManageMenu = false;
        confirmingUninstall = true;
    }

    /**
     * Deletes the game, after the question of `askUninstall` was confirmed
     */
    async function handleUninstall() {
        confirmingUninstall = false;
        isUninstalling = true;
        try {
            await uninstallGame(currentGameId);
            markUninstalled(currentGameId);
            await refreshLibrary();
        } catch (err: any) {
            console.error("Uninstall failed:", err);
            errorMsg = $t('error.uninstall') + err.toString();
        } finally {
            isUninstalling = false;
        }
    }

    /**
     * Saves the local settings
     */
    async function handleSaveConfig() {
        savingConfig = true;
        configMessage = "";
        try {
            await updateGameConfig(currentGameId, gameConfig);
            configMessage = $t('common.saved');
            await refreshReadiness();
        } catch (err: any) {
            configMessage = err.toString();
        } finally {
            savingConfig = false;
        }
    }

    /**
     * One line for the status: the most important result of the entries
     * @param report: SyncReport | null
     * @return string
     */
    function saveSummary(report: SyncReport | null): string {
        if (!report) return $t('saves.status.not_synced_yet');
        if (report.entries.length === 0) return $t('saves.no_entries_short');
        const statuses = report.entries.map((r) => r.status.status);
        if (statuses.includes('conflict')) return $t('saves.status.conflict');
        if (statuses.includes('error') || statuses.includes('invalid')) return $t('saves.status.error');
        if (statuses.includes('downloaded')) return $t('saves.status.downloaded');
        if (statuses.includes('uploaded')) return $t('saves.status.uploaded');
        if (statuses.includes('skipped')) return $t('saves.status.skipped');
        return $t('saves.status.upToDate');
    }

    /**
     * Syncs the saves by hand
     * @param resolutions: Record<string, SaveResolution> | null choice per conflict
     * @param askOnConflict: boolean show the conflict dialog
     */
    async function handleManualSync(resolutions: Record<string, SaveResolution> | null = null, askOnConflict = true) {
        if (isSyncing || !owningGameId) return;
        isSyncing = true;
        try {
            const report = await syncSavegames(currentGameId, owningGameId, jwtToken, resolutions);
            lastSaveReport = report;
            const open = report.entries.filter((r) => r.status.status === 'conflict' && !r.status.pending);
            manualConflicts = open.length > 0 && askOnConflict ? open : null;
        } catch (err) {
            console.error('Save sync failed:', err);
            lastSaveReport = { entries: [] };
        } finally {
            isSyncing = false;
        }
    }

    /**
     * Starts the game
     */
    async function handlePlay() {
        showRemoteDropdown = false;
        if (launching || isRunning || !owningGameId) return;
        launching = true;
        launchError = "";
        launchMessage = $t('run.starting');

        try {
            await launchWithSaveDecisions(currentGameId, owningGameId, jwtToken, askInThisWindow(game?.title ?? ''));
            launchMessage = "";
        } catch (err) {
            if (err instanceof LaunchCancelled) {
                launchMessage = $t('saves.launch_cancelled');
                return;
            }
            await handleLaunchError(err as LaunchError);
        } finally {
            launching = false;
        }
    }


    /**
     * Stops the game
     */
    async function handleStop() {
        try {
            await stopGame(currentGameId);
        } catch (err) {
            console.warn("stop_game:", err);
        }
    }

    /**
     * Opens a game folder
     * @param pathType: 'game' | 'prefix' game or prefix
     */
    async function openInFileManager(pathType: 'game' | 'prefix') {
        try {
            await invoke('open_in_file_manager', {
                basePath,
                serverUrl,
                userId,
                gameId: currentGameId,
                pathType
            });
        } catch (e) {
            console.error("Failed to open file manager:", e);
            launchError = translateBackendError(e);
        }
        showManageMenu = false;
    }

    /**
     * Runs a chosen program in the prefix
     */
    async function handleRunInstallerInPrefix() {
        showManageMenu = false;
        try {
            const selected = await open({
                multiple: false,
                filters: [{
                    name: 'Executables / Installers',
                    extensions: ['exe', 'msi', 'bat']
                }]
            });

            if (selected && typeof selected === 'string') {
                await invoke('run_installer_in_prefix', {
                    basePath,
                    serverUrl,
                    userId,
                    gameId: currentGameId,
                    filePath: selected
                });
            }
        } catch (err) {
            console.error("Failed to run installer in prefix:", err);
            void showAlert($t('common.error'), $t('game_page.run_installer_error', { values: { error: String(err) } }), $t('common.close'));
        }
    }

    /**
     * Opens the save manager
     */
    function openSaveGameManager() {
        showManageMenu = false;
        showSaveGameManager = true;
    }

    /**
     * Playtime in hours
     * @param seconds: number seconds
     * @return string Text
     */
    function formatPlaytimeHours(seconds: number): string {
        if (!seconds || seconds <= 0) return `0 ${$t('common.hours_short')}`;
        const hours = (seconds / 3600).toFixed(1).replace('.', ',');
        return `${hours} ${$t('common.hours')}`;
    }

    /**
     * Last played text
     * @param timestampSecs: number | null | undefined time in seconds
     * @return string Text
     */
    function formatLastPlayed(timestampSecs: number | null | undefined): string {
        if (!timestampSecs) return $t('game_page.never_played');

        const date = new Date(timestampSecs * 1000);
        const timezone = localStorage.getItem('app_timezone') || 'Europe/Berlin';
        let countryCode = localStorage.getItem('country_code') || '';

        if (countryCode.length !== 2) {
            countryCode = $t('short_lang') === 'de' ? 'DE' : 'US';
        }

        const localeTag = `${$t('short_lang')}-${countryCode}`;

        return date.toLocaleDateString(localeTag, {
            day: '2-digit',
            month: 'short',
            year: 'numeric',
            hour: '2-digit',
            minute: '2-digit',
            timeZone: timezone
        });
    }

    /**
     * Playtime of a game
     * @param gameId: string game id
     * @return number Seconds
     */
    function getPlaytimeSeconds(gameId: string): number {
        return $installedGames[gameId]?.playtime_seconds || 0;
    }

    /**
     * Flips the sort order
     */
    function toggleSortOrder() {
        sidebarSortOrder.update(curr => curr === 'asc' ? 'desc' : 'asc');
    }

    /**
     * Runs the install steps again
     */
    async function handleReinitialize() {
        showManageMenu = false;
        isReinitializing = true;

        try {
            const newConfig = await invoke<GameConfig>('reinitialize_game', {
                basePath,
                serverUrl,
                userId,
                gameId: currentGameId,
                jwt: jwtToken
            });
            gameConfig = newConfig;
            await refreshReadiness();
        } catch (err: any) {
            console.error("Reinitialization failed:", err);
        } finally {
            isReinitializing = false;
        }
    }

    /**
     * Installs on another device
     * @param device: OnlineDeviceInfo device
     */
    async function handleRemoteInstall(device: OnlineDeviceInfo) {
        if (!game) return;
        showRemoteDropdown = false;
        installError = "";
        if (!$can('game.download')) {
            showInstallError($t('game_page.no_download_permission'));
            return;
        }
        selectedTargetMode = device.deviceId;
        try {
            await sendRemoteDeviceCommand({
                targetDeviceId: device.deviceId,
                type: 'DOWNLOAD_GAME',
                gameId: game.id
            });
        } catch (err: any) {
            launchError = String(err);
        }
    }

    /**
     * Starts remote play or asks for the mode
     * @param device: OnlineDeviceInfo device
     */
    function handleRemotePlayClick(device: OnlineDeviceInfo) {
        showRemoteDropdown = false;
        selectedTargetMode = device.deviceId;
        if (device.runningGameId === currentGameId) {
            remotePlayPromptDevice = device;
            return;
        }
        void triggerRemotePlaySession(device, 'launch');
    }

    /**
     * Remote Play host: opens a window that shows the own outgoing stream, picture + sound
     */
    async function openSelfView() {
        const existing = await WebviewWindow.getByLabel('stream-self-view-window').catch(() => null);
        if (existing) {
            await existing.setFocus();
            return;
        }
        try {
            await invoke('set_stream_self_view', { enabled: true, audio: true });
        } catch (err) {
            launchError = translateBackendError(err);
            return;
        }
        const title = game?.title ?? '';
        const url = `/screens/multiplayer?watchPeer=${encodeURIComponent(LOCAL_PREVIEW_ID)}&peerName=${encodeURIComponent(title)}&selfView=1`;
        const win = new WebviewWindow('stream-self-view-window', {
            url,
            title: `${$t('game_page.remote_play.self_view')} - ${title}`,
            width: 1280,
            height: 760,
            minWidth: 480,
            minHeight: 300,
            resizable: true,
            focus: true,
            // Fream's own title bar, like the stream viewer, no system window frame
            decorations: false
        });
        win.once('tauri://destroyed', () => {
            void invoke('set_stream_self_view', { enabled: false, audio: false }).catch(() => {});
        });
    }

    /**
     * Starts remote play with a device
     * @param device: OnlineDeviceInfo device
     * @param mode: 'launch' | 'attach' mode
     */
    async function triggerRemotePlaySession(device: OnlineDeviceInfo, mode: 'launch' | 'attach') {
        if (!game || startingRemotePlay) return;
        remotePlayPromptDevice = null;
        showRemoteDropdown = false;
        startingRemotePlay = true;
        launchError = "";
        launchMessage = $t('game_page.remote_play.starting_remote', { values: { device: device.deviceName } });

        try {
            const ourDeviceId = (await ensureLocalDevice()).id;
            const remoteDeviceId = device.deviceId;
            // Must be a valid UUIDv4 because backend SignalingMessage.networkId is java.util.UUID!
            const sessionId = generateUuidV4();
            // PHYSICAL pixels: `window.screen` is in logical pixels, so with display scaling, e.g. 125 % the
            // game used to render below this screen's resolution and got upscaled here, blurry with any codec
            const [clientWidth, clientHeight] = await physicalScreenSize();
            console.info(`[RemotePlay] requesting render resolution ${clientWidth}x${clientHeight}`);
            const codec = codecForNewSession();

            // Send START_REMOTE_PLAY command to Main PC FIRST
            await sendRemoteDeviceCommand({
                targetDeviceId: remoteDeviceId,
                type: 'START_REMOTE_PLAY',
                gameId: currentGameId,
                sessionId,
                clientWidth,
                clientHeight,
                launchMode: mode,
                codec,
                maxFps: loadMaxFpsPref()
            });

            // Start local ephemeral P2P client receiver
            const clientCfg = await startRemotePlayClient({
                ourDeviceId,
                remoteDeviceId,
                gameId: currentGameId,
                sessionId,
                jwt: jwtToken,
                serverUrl
            });

            // Open the StreamViewer window watching `remoteDeviceId`
            const existing = await WebviewWindow.getByLabel('stream-viewer-window').catch(() => null);
            if (existing) {
                await existing.setFocus();
            } else {
                const wsPortParam = clientCfg?.wsPort || 0;
                const url = `/screens/multiplayer?watchPeer=${encodeURIComponent(remoteDeviceId)}&peerName=${encodeURIComponent(`${game.title} (${device.deviceName})`)}&wsPort=${wsPortParam}&remotePlay=1`;
                const win = new WebviewWindow('stream-viewer-window', {
                    url,
                    title: `Remote Play - ${game.title} (${device.deviceName})`,
                    width: 1280,
                    height: 800,
                    minWidth: 640,
                    minHeight: 420,
                    resizable: true,
                    focus: true,
                    decorations: false
                });
                win.once('tauri://destroyed', () => {
                    void sendRemoteDeviceCommand({
                        targetDeviceId: remoteDeviceId,
                        type: 'STOP_REMOTE_PLAY',
                        gameId: currentGameId,
                        sessionId
                    }).catch(() => {});
                    void stopRemotePlaySession().catch(() => {});
                });
            }
            launchMessage = "";
        } catch (err: any) {
            console.error('Remote Play start error:', err);
            launchError = translateBackendError(err);
            launchMessage = "";
        } finally {
            startingRemotePlay = false;
        }
    }
</script>

<svelte:window onclick={closeAllDropdowns} />

<div class="page-wrapper">
    <PluginArea name="library.game.top" context={{ gameId: currentGameId }} />
    <aside class="sidebar-navigation">
        <div class="sidebar-header-controls">
            <a href="/screens/library" class="back-to-lib-btn">
                <span>{$t('game_page.back_to_library')}</span>
            </a>

            <div class="sidebar-search-row">
                <div class="search-box">
                    <input
                            type="text"
                            placeholder={$t('catalog.search_placeholder')}
                            bind:value={$sidebarSearchTerm}
                    />
                </div>

                <button
                        class="btn-icon"
                        title={$t('catalog.filter')}
                        class:active={$showSidebarFilters || $sidebarSelectedGenres.length > 0 || $sidebarYearQuery !== "" || $sidebarSelectedPlatforms.length > 0}
                        onclick={(e) => { e.stopPropagation(); showSidebarFilters.update(v => !v); }}
                >
                    <svg viewBox="0 0 24 24">
                        <path d="M3 4C3 3.44772 3.44772 3 4 3H20C20.5523 3 21 3.44772 21 4V6.58579C21 6.851 20.8946 7.10536 20.7071 7.29289L14.2929 13.7071C14.1054 13.8946 14 14.149 14 14.4142V19.5C14 19.8824 13.7745 20.2227 13.419 20.3705L10.419 21.6205C9.84519 21.8596 9 21.4395 9 20.75V14.4142C9 14.149 8.89464 13.8946 8.70711 13.7071L2.29289 7.29289C2.10536 7.10536 2 6.851 2 6.58579V4C2 3.44772 2.44772 3 3 3Z"/>
                    </svg>
                </button>
            </div>

            {#if $showSidebarFilters}
                <div class="sidebar-filter-bar">
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <div class="filter-dropdown-container" onclick={(e) => e.stopPropagation()}>
                        <button
                                class="dropdown-trigger"
                                class:open={$sidebarOpenDropdown === 'genre'}
                                onclick={() => sidebarOpenDropdown.update(curr => curr === 'genre' ? null : 'genre')}
                        >
                            <span class="selected-value">
                                {$sidebarSelectedGenres.length === 0 ? $t('catalog.all_genres') : `Genres (${$sidebarSelectedGenres.length})`}
                            </span>
                            <span class="arrow">▼</span>
                        </button>

                        {#if $sidebarOpenDropdown === 'genre'}
                            <div class="filter-dropdown-menu">
                                {#each $cachedSidebarAvailableGenres as genre}
                                    <label class="filter-checkbox-item">
                                        <input
                                                type="checkbox"
                                                checked={$sidebarSelectedGenres.includes(genre)}
                                                onchange={() => toggleSidebarGenreFilter(genre)}
                                        />
                                        <span>{genre}</span>
                                    </label>
                                {/each}
                            </div>
                        {/if}
                    </div>

                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <div class="filter-dropdown-container" onclick={(e) => e.stopPropagation()}>
                        <button
                                class="dropdown-trigger"
                                class:open={$sidebarOpenDropdown === 'platform'}
                                onclick={() => sidebarOpenDropdown.update(curr => curr === 'platform' ? null : 'platform')}
                        >
                            <span class="selected-value">
                                {$sidebarSelectedPlatforms.length === 0 ? $t('catalog.all_platforms') : `${$t('catalog.platform')} (${$sidebarSelectedPlatforms.length})`}
                            </span>
                            <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                        </button>

                        {#if $sidebarOpenDropdown === 'platform'}
                            <div class="filter-dropdown-menu">
                                {#each sidebarPlatforms as p (p.id)}
                                    <label class="filter-checkbox-item">
                                        <input
                                                type="checkbox"
                                                checked={$sidebarSelectedPlatforms.includes(p.id)}
                                                onchange={() => togglePlatformFilter(p.id)}
                                        />
                                        <span>{p.name}</span>
                                    </label>
                                {:else}
                                    <span class="filter-empty">{$t('catalog.no_platforms')}</span>
                                {/each}
                            </div>
                        {/if}

                        <input
                                type="text"
                                class="filter-input-year"
                                style="margin-top: 10px;"
                                placeholder={$t('catalog.year')}
                                bind:value={$sidebarYearQuery}
                        />
                    </div>

                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <div class="filter-dropdown-container" onclick={(e) => e.stopPropagation()}>
                        <button
                                class="dropdown-trigger"
                                class:open={$sidebarOpenDropdown === 'sort'}
                                onclick={() => sidebarOpenDropdown.update(curr => curr === 'sort' ? null : 'sort')}
                        >
                            <span class="selected-value">
                                {$t('catalog.sort_prefix')}: {$sidebarSortBy === 'title' ? $t('catalog.sort_title') : $sidebarSortBy === 'year' ? $t('catalog.sort_year') : $t('catalog.sort_playtime')}
                            </span>
                            <span class="arrow">▼</span>
                        </button>

                        {#if $sidebarOpenDropdown === 'sort'}
                            <div class="filter-dropdown-menu">
                                <label class="filter-checkbox-item">
                                    <input type="radio" name="side_sort" checked={$sidebarSortBy === 'title'} onchange={() => sidebarSortBy.set('title')} />
                                    <span>{$t('catalog.sort_title_az')}</span>
                                </label>
                                <label class="filter-checkbox-item">
                                    <input type="radio" name="side_sort" checked={$sidebarSortBy === 'year'} onchange={() => sidebarSortBy.set('year')} />
                                    <span>{$t('catalog.sort_year')}</span>
                                </label>
                                <label class="filter-checkbox-item">
                                    <input type="radio" name="side_sort" checked={$sidebarSortBy === 'playtime'} onchange={() => sidebarSortBy.set('playtime')} />
                                    <span>{$t('catalog.sort_playtime')}</span>
                                </label>
                            </div>
                        {/if}
                    </div>

                    <button class="sort-direction-btn" title={$t('catalog.toggle_sort_direction')} onclick={toggleSortOrder}>
                        {$sidebarSortOrder === 'asc' ? 'ASC' : 'DESC'}
                    </button>
                </div>
            {/if}
        </div>

        <div class="sidebar-count-header">
            {$t('library_page.games_title')} ({sidebarFilteredGames.length})
        </div>

        <div class="sidebar-games-scroll">
            {#each sidebarFilteredGames as sidebarGame (sidebarGame.id)}
                <a
                        href="/screens/library/game/{sidebarGame.id}"
                        class="sidebar-game-link"
                        class:active={sidebarGame.id === currentGameId}
                        class:installed={$installedGames[sidebarGame.id]?.installed}
                >
                    {#if sidebarGame.coverID || sidebarGame.coverMediaId}
                        <img src={getCoverUrl(sidebarGame.coverID || sidebarGame.coverMediaId)} alt="" class="sidebar-mini-cover" />
                    {:else}
                        <span class="sidebar-mini-cover"></span>
                    {/if}
                    <span>{sidebarGame.title}</span>
                </a>
            {/each}
        </div>
    </aside>

    <main class="main-game-container">
        <div class="main-content-wrapper">
            {#if gameLoading}
                <div class="loading-state">
                    <div class="spinner"></div>
                    <p>{$t('catalog.loading')}</p>
                </div>
            {:else if errorMsg && !game}
                <div class="error-state">
                    <p>{errorMsg}</p>
                </div>
            {:else if game && isOwned}
                <div class="hero-banner-container">
                    <div class="hero-banner">
                        <img src={getBannerUrl(game.bannerID || game.bannerMediaId, game.coverID || game.coverMediaId)} alt={game.title} />
                        <div class="hero-overlay"></div>

                        {#if logoUrl}
                            <div class="hero-logo-container">
                                <img src={logoUrl} alt={game.title} class="hero-logo" />
                            </div>
                        {/if}

                        <div class="hero-content">
                            <div class="hero-content-left">
                                {#if !logoUrl}
                                    <h1 class="game-detail-title">{game.title}</h1>
                                {/if}
                                <div class="game-tags">
                                    {#if knownYear(game.releaseYear)}
                                        <button
                                                class="tag year clickable"
                                                class:active={$sidebarYearQuery === String(game.releaseYear)}
                                                title={$t('catalog.filter_by_year')}
                                                onclick={() => game && clickYearTag(game.releaseYear)}
                                        >
                                            {game.releaseYear}
                                        </button>
                                    {:else}
                                        <span class="tag year">{displayYear(game.releaseYear)}</span>
                                    {/if}
                                    {#if game.genres}
                                        {#each game.genres.split(',') as genreTag}
                                            {@const trimmedGenre = genreTag.trim()}
                                            <button
                                                    class="tag genre clickable"
                                                    class:active={$sidebarSelectedGenres.includes(trimmedGenre)}
                                                    title={$t('catalog.filter_by_genre')}
                                                    onclick={() => clickGenreTag(trimmedGenre)}
                                            >
                                                {trimmedGenre}
                                            </button>
                                        {/each}
                                    {/if}
                                </div>
                            </div>
                            <a href="/screens/catalog/game/{game.id}" class="btn-shop-page">
                                {$t('game_page.catalog_page')}
                            </a>
                        </div>
                    </div>

                    <div class="fream-action-bar">
                        <div class="fream-actions-left">
                            <!-- svelte-ignore a11y_no_static_element_interactions -->
                            <!-- svelte-ignore a11y_click_events_have_key_events -->
                            <div class="dropdown-container" style="display: flex; align-items: stretch; position: relative;" onclick={(e) => e.stopPropagation()}>
                                {#if isUninstalling}
                                    <button class="btn-fream-play running" disabled>
                                        {$t('game_page.uninstalling')}
                                    </button>
                                {:else if activeRemoteDevice}
                                    {@const remInstalled = activeRemoteDevice.installedGameIds?.includes(currentGameId)}
                                    {@const remDl = activeRemoteDevice.activeDownloads?.[currentGameId]}
                                    {#if remDl !== undefined}
                                        <button class="btn-fream-play install" disabled style="border-top-right-radius: 0; border-bottom-right-radius: 0;">
                                            {$t('game_page.remote_play.downloading_on', { values: { device: activeRemoteDevice.deviceName, progress: remDl } })}
                                        </button>
                                    {:else if remInstalled}
                                        <button
                                                class="btn-fream-play"
                                                style="border-top-right-radius: 0; border-bottom-right-radius: 0; display: flex; flex-direction: column; align-items: flex-start; justify-content: center; line-height: 1.15; padding-top: 6px; padding-bottom: 6px;"
                                                disabled={startingRemotePlay || !$can('remoteplay.own')}
                                                title={$can('remoteplay.own') ? '' : $t('common.no_permission')}
                                                onclick={() => activeRemoteDevice && handleRemotePlayClick(activeRemoteDevice)}
                                        >
                                            <span>{startingRemotePlay ? $t('run.starting') : $t('game_page.remote_play.stream_btn')}</span>
                                            <small style="font-size: 10px; font-weight: 500; opacity: 0.85; text-transform: none;">
                                                {$t('game_page.remote_play.from_device', { values: { device: activeRemoteDevice.deviceName } })}
                                            </small>
                                        </button>
                                    {:else}
                                        <button
                                                class="btn-fream-play install"
                                                class:locked={!$can('game.download')}
                                                style="border-top-right-radius: 0; border-bottom-right-radius: 0;"
                                                    onclick={() => activeRemoteDevice && handleRemoteInstall(activeRemoteDevice)}
                                                title={$can('game.download') ? '' : $t('common.no_permission')}
                                        >
                                            {$t('game_page.remote_play.install_on', { values: { device: activeRemoteDevice.deviceName } })}
                                        </button>
                                    {/if}
                                {:else if isInstalled}
                                    {#if isRunning}
                                        <button
                                                class="btn-fream-play running"
                                                style={hasDropdown ? "border-top-right-radius: 0; border-bottom-right-radius: 0;" : ""}
                                                onclick={handleStop}
                                        >
                                            {$t('run.stop').toUpperCase()}
                                        </button>
                                    {:else}
                                        <button
                                                class="btn-fream-play"
                                                style={hasDropdown ? "border-top-right-radius: 0; border-bottom-right-radius: 0;" : ""}
                                                disabled={launching || !gameConfig.executor_id}
                                                onclick={handlePlay}
                                        >
                                            {launching ? $t('run.starting') : $t('game_page.play')}
                                        </button>
                                    {/if}
                                {:else if isDownloading && currentDownload}
                                    {@const dl = currentDownload}
                                    {@const percent = Math.floor(Math.min(100, Math.max(0, dl.progress)))}
                                    <button
                                            class="btn-fream-play btn-download-progress"
                                            class:halted={dl.status !== 'active'}
                                            style="--dl-progress: {percent}%; {hasDropdown ? 'border-top-right-radius: 0; border-bottom-right-radius: 0;' : ''}"
                                            title={dl.error ?? ''}
                                            aria-label={$t('game_page.download_abort')}
                                            onclick={() => downloadStore.cancel(dl.id)}
                                    >
                                        <span class="dl-fill" aria-hidden="true"></span>
                                        <span class="dl-label dl-status">
                                            {$t(dl.status === 'active' ? (dl.importSource ? 'game_page.download_importing' : 'game_page.download_progress') : dl.status === 'queued' ? 'game_page.download_queued' : 'game_page.download_paused', { values: { progress: percent } })}
                                        </span>
                                        <span class="dl-label dl-abort">{$t('game_page.download_abort')}</span>
                                    </button>
                                {:else}
                                    <!-- Without the right the button stays clickable but grey and says why; a click shows the
                                         message below (a disabled button looked active and clicks seemed to do nothing). -->
                                    <button
                                            class="btn-fream-play install"
                                            class:locked={!$can('game.download')}
                                            style={hasDropdown ? "border-top-right-radius: 0; border-bottom-right-radius: 0;" : ""}
                                            onclick={handleInstall}
                                            title={$can('game.download') ? '' : $t('common.no_permission')}
                                    >
                                        <span>{$t('game_page.install')}</span>
                                        {#if !$can('game.download')}
                                            <small class="locked-reason">{$t('game_page.no_download_permission')}</small>
                                        {/if}
                                    </button>
                                {/if}

                                {#if hasDropdown}
                                    <button
                                            type="button"
                                            class="btn-fream-play"
                                            class:install={!isInstalled && (!activeRemoteDevice || !activeRemoteDevice.installedGameIds?.includes(currentGameId))}
                                            class:running={!isUninstalling && !activeRemoteDevice && isInstalled && isRunning}
                                            style="padding: 0 12px; min-width: 36px; border-top-left-radius: 0; border-bottom-left-radius: 0; border-left: 1px solid rgba(0, 0, 0, 0.35); display: flex; align-items: center; justify-content: center;"
                                            onclick={() => { showManageMenu = false; showRemoteDropdown = !showRemoteDropdown; }}
                                            aria-label={$t('game_page.remote_play.options')}
                                    >
                                        <svg viewBox="0 0 24 24" style="width: 16px; height: 16px; fill: currentColor;">
                                            <path d="M7 10l5 5 5-5z" />
                                        </svg>
                                    </button>
                                {/if}

                                {#if showRemoteDropdown && hasDropdown}
                                    <div
                                            class="dropdown-menu"
                                            style="left: 0; top: calc(100% + 6px); min-width: 290px; z-index: 120; padding: 6px 0;"
                                    >
                                        {#if hostingHere}
                                            <button
                                                    type="button"
                                                    class="dropdown-item"
                                                    style="display: flex; flex-direction: column; align-items: flex-start; gap: 2px; padding: 8px 14px;"
                                                    onclick={() => { showRemoteDropdown = false; void openSelfView(); }}
                                            >
                                                <span style="font-weight: 700; color: #f8fafc;">{$t('game_page.remote_play.self_view')}</span>
                                                <span style="font-size: 11px; opacity: 0.7;">{$t('game_page.remote_play.self_view_sub')}</span>
                                            </button>
                                            <div style="height: 1px; background: rgba(148, 163, 184, 0.15); margin: 4px 0;"></div>
                                        {/if}
                                        <button
                                                type="button"
                                                class="dropdown-item"
                                                style="display: flex; flex-direction: column; align-items: flex-start; gap: 2px; padding: 8px 14px;"
                                                onclick={() => {
                                                    selectedTargetMode = 'local';
                                                    showRemoteDropdown = false;
                                                    if (isInstalled && !isRunning) {
                                                        void handlePlay();
                                                    } else if (!isInstalled && !isDownloading) {
                                                        handleInstall();
                                                    }
                                                }}
                                        >
                                            <span style="font-weight: 700; color: #f8fafc;">
                                                {$t('game_page.remote_play.this_computer')}
                                            </span>
                                            <span style="font-size: 11px; opacity: 0.7;">
                                                {isInstalled ? $t('game_page.remote_play.local_ready') : $t('game_page.remote_play.local_not_installed')}
                                            </span>
                                        </button>

                                        <div style="height: 1px; background: rgba(148, 163, 184, 0.15); margin: 4px 0;"></div>

                                        {#each $otherAccountDevices as dev (dev.deviceId)}
                                            {@const remInstalled = dev.installedGameIds?.includes(currentGameId)}
                                            {@const remRunning = dev.runningGameId === currentGameId}
                                            {@const remDl = dev.activeDownloads?.[currentGameId]}

                                            {#if remDl !== undefined}
                                                <button
                                                        type="button"
                                                        class="dropdown-item"
                                                        disabled
                                                        style="display: flex; flex-direction: column; align-items: flex-start; gap: 2px; padding: 8px 14px; opacity: 0.65;"
                                                >
                                                    <span style="font-weight: 700;">{dev.deviceName}</span>
                                                    <span style="font-size: 11px; color: #38bdf8;">
                                                        {$t('game_page.remote_play.downloading_on', { values: { device: dev.deviceName, progress: remDl } })}
                                                    </span>
                                                </button>
                                            {:else if remInstalled}
                                                <button
                                                        type="button"
                                                        class="dropdown-item"
                                                        style="display: flex; flex-direction: column; align-items: flex-start; gap: 2px; padding: 8px 14px;"
                                                        onclick={() => handleRemotePlayClick(dev)}
                                                        disabled={!$can('remoteplay.own')}
                                                >
                                                    <span style="font-weight: 700; color: #f8fafc;">{dev.deviceName}</span>
                                                    <span style="font-size: 11px; color: #38bdf8;">
                                                        {remRunning
                                                            ? $t('game_page.remote_play.connect_running', { values: { device: dev.deviceName } })
                                                            : $t('game_page.remote_play.start_on', { values: { device: dev.deviceName } })}
                                                    </span>
                                                </button>
                                            {:else}
                                                <button
                                                        type="button"
                                                        class="dropdown-item"
                                                        style="display: flex; flex-direction: column; align-items: flex-start; gap: 2px; padding: 8px 14px;"
                                                        onclick={() => handleRemoteInstall(dev)}
                                                        disabled={!$can('game.download')}
                                                >
                                                    <span style="font-weight: 700; color: #f8fafc;">{dev.deviceName}</span>
                                                    <span style="font-size: 11px; opacity: 0.75;">
                                                        {$t('game_page.remote_play.install_on', { values: { device: dev.deviceName } })}
                                                    </span>
                                                </button>
                                            {/if}
                                        {/each}
                                    </div>
                                {/if}
                            </div>

                            {#if isInstalled}
                                <!-- svelte-ignore a11y_no_static_element_interactions -->
                                <!-- svelte-ignore a11y_click_events_have_key_events -->
                                <div class="fream-status-item clickable" role="button" tabindex="0" onclick={() => handleManualSync()} title={$t('game_page.click_to_sync')}>
                                    <span class="status-label">{$t('game_page.cloud_status')}</span>
                                    <span class="status-value highlight">
                                        {#if isSyncing}
                                            {$t('saves.syncing')}
                                        {:else}
                                            {syncResultMsg}
                                        {/if}
                                    </span>
                                </div>

                                <div class="fream-status-item">
                                    <span class="status-label">{$t('game_page.last_played')}</span>
                                    <span class="status-value">
                                        {formatLastPlayed(gameConfig.last_played)}
                                    </span>
                                </div>

                                <div class="fream-status-item">
                                    <span class="status-label">{$t('game_page.playtime')}</span>
                                    <span class="status-value">
                                        {formatPlaytimeHours(totalPlaytimeSeconds)}
                                    </span>
                                </div>
                            {:else if !isDownloading}
                                <div class="needed-space-inline size-hint" title={$t('game_page.download_size_hint')}>
                                    <span class="space-label">{$t('game_page.download_size')}</span>
                                    <span class="space-val">{gameSizeGB} GB</span>
                                </div>
                            {/if}
                        </div>

                        <div class="fream-actions-right">
                            {#if !isInstalled && !isDownloading && !activeRemoteDevice && game}
                                <button class="fream-icon-btn" onclick={openImportDialog} title={$t('game_page.import_title')}>
                                    {$t('game_page.import')}
                                </button>
                            {/if}
                            <button class="fream-icon-btn" onclick={() => showInfo = !showInfo}>
                                {showInfo ? $t('game_page.info_close') : $t('game_page.info_open')}
                            </button>
                            {#if isInstalled}
                                <div class="dropdown-container">
                                    <button class="fream-icon-btn" onclick={(e) => { e.stopPropagation(); toggleManageMenu(); }}>
                                        {$t('game_page.manage')}
                                    </button>
                                    {#if showManageMenu}
                                        <!-- svelte-ignore a11y_no_static_element_interactions -->
                                        <!-- svelte-ignore a11y_click_events_have_key_events -->
                                        <div
                                                class="dropdown-menu"
                                                bind:this={menuElement}
                                                style={menuOffsetStyle}
                                                onclick={(e) => e.stopPropagation()}
                                        >
                                            <button class="dropdown-item" onclick={() => { showSettings = !showSettings; showManageMenu = false; }}>
                                                {$t('game_page.settings')}
                                            </button>
                                            {#if $can('savegame.sync')}
                                                <button class="dropdown-item" onclick={openSaveGameManager}>
                                                    {$t('game_page.manage_saves')}
                                                </button>
                                            {/if}
                                            <button class="dropdown-item" onclick={handleRunInstallerInPrefix}>
                                                {$t('game_page.run_installer_in_prefix')}
                                            </button>
                                            <button class="dropdown-item" onclick={() => openInFileManager('game')}>
                                                {$t('game_page.open_game_folder')}
                                            </button>
                                            <button class="dropdown-item" onclick={() => openInFileManager('prefix')}>
                                                {$t('game_page.open_prefix_folder')}
                                            </button>
                                            <button class="dropdown-item" disabled={isReinitializing} onclick={handleReinitialize}>
                                                {isReinitializing ? ($t('game_page.reinitializing')) : $t('game_page.reinitialize')}
                                            </button>
                                            <button class="dropdown-item" disabled={isUninstalling} onclick={askUninstall}>
                                                {isUninstalling ? ($t('game_page.uninstalling')) : $t('game_page.uninstall')}
                                            </button>
                                        </div>
                                    {/if}
                                </div>
                            {/if}
                        </div>
                    </div>
                </div>

                {#if launchMessage || launchError || configWarning || installError || downloadFailure}
                    <div style="margin-bottom: 15px;" bind:this={alertsEl}>
                        {#if launchMessage}
                            <div class="alert info">{launchMessage}</div>
                        {/if}
                        {#if launchError}
                            <div class="alert error" style="white-space: pre-line; overflow-wrap: anywhere;">{launchError}</div>
                        {/if}
                        {#if installError || downloadFailure}
                            <div class="alert error" role="alert" style="white-space: pre-line; overflow-wrap: anywhere;">
                                {installError || downloadFailure}
                                {#if storageMissing && installError}
                                    <button type="button" class="alert-link" onclick={() => goto('/screens/settings#storage')}>{$t('game_page.set_storage')}</button>
                                {/if}
                            </div>
                        {/if}
                        {#if configWarning}
                            <div class="alert warning">{configWarning}</div>
                        {/if}
                    </div>
                {/if}

                {#if showInfo}
                    <section class="collapsible-content">
                        <h3>{$t('game_page.info')}</h3>
                        <p class="description-text">
                            {game.description || $t('catalog.no_description')}
                        </p>
                    </section>
                {/if}

                {#if showSettings && isInstalled}
                    <div class="collapsible-settings-panel">
                        <h2>{$t('game_page.launch_settings')}</h2>
                        <div class="config-form">
                            <label class="config-field">
                                {$t('game_page.start_options')}
                                <input
                                        type="text"
                                        class="form-input"
                                        bind:value={gameConfig.start_options}
                                        placeholder="-vulkan -fullscreen"
                                />
                                <span class="field-hint">{$t('game_page.start_options_hint')}</span>
                            </label>

                            <label class="config-field">
                                {$t('game_page.proton_version')}
                                <select
                                        class="form-input"
                                        bind:value={gameConfig.executor_id}
                                >
                                    <option value={null}>{$t('game_page.no_runtime')}</option>

                                    {#if gameLinuxExecutors.length > 0}
                                        <optgroup label={$t('game_page.recommended_executors')}>
                                            {#each gameLinuxExecutors as exec (exec.id)}
                                                {@const isLocal = isExecutorReadyLocally(exec)}
                                                <option value={exec.id}>
                                                    {exec.name} {formatExecutorSubtitle(exec)}{isLocal ? ' (OK)' : ''}
                                                </option>
                                            {/each}
                                        </optgroup>
                                    {/if}

                                    {#if otherLinuxExecutors.length > 0}
                                        <optgroup label={$t('game_page.other_linux_executors')}>
                                            {#each otherLinuxExecutors as exec (exec.id)}
                                                {@const isLocal = isExecutorReadyLocally(exec)}
                                                <option value={exec.id}>
                                                    {exec.name} {formatExecutorSubtitle(exec)}{isLocal ? ' (OK)' : ''}
                                                </option>
                                            {/each}
                                        </optgroup>
                                    {/if}
                                </select>
                                <span class="field-hint">{$t('game_page.proton_version_hint')}</span>
                            </label>

                            <label class="config-field">
                                {$t('game_page.exe_path')}
                                <input
                                        type="text"
                                        class="form-input"
                                        bind:value={gameConfig.exe_path}
                                        placeholder="Game/game.exe"
                                />
                                <span class="field-hint">{$t('game_page.exe_path_hint')}</span>
                            </label>


                            <label class="config-check">
                                <input
                                        type="checkbox"
                                        bind:checked={gameConfig.isolate_network}
                                />
                                <span>
                                    <span class="config-check-title">{$t('game_page.isolate_network')}</span>
                                    <span class="config-check-hint">{$t('game_page.isolate_network_hint')}</span>
                                </span>
                            </label>

                            <div class="form-actions">
                                <button class="btn-action" onclick={handleSaveConfig} disabled={savingConfig}>
                                    {savingConfig ? $t('common.saving') : $t('common.save')}
                                </button>
                                {#if configMessage}
                                    <span class="config-message">{configMessage}</span>
                                {/if}
                            </div>
                        </div>
                    </div>
                {/if}

                <div class="content-grid" style="margin-top: 20px;">
                    <div class="sidebar">
                        <div class="cover-card">
                            {#if game.coverID || game.coverMediaId}
                                <img src={getCoverUrl(game.coverID || game.coverMediaId)} alt={game.title} />
                            {/if}
                        </div>

                        <div class="compatibility-box">
                            {#if isSystemCompatible}
                                <div class="compat-status success">
                                    <span>{$t('game_page.compatible')}</span>
                                </div>
                            {:else}
                                <div class="compat-status warning">
                                    <span>{$t('game_page.not_compatible')}</span>
                                </div>
                            {/if}
                            {#if game.platformId && game.platformName}
                                <div class="compat-platform">
                                    <p class="compat-note">{$t('game_page.platform')}</p>
                                    <button
                                            class="platform-chip"
                                            class:active={$sidebarSelectedPlatforms.includes(game.platformId)}
                                            title={$t('game_page.filter_platform')}
                                            onclick={() => togglePlatformFilter(game?.platformId ?? "")}
                                    >{game.platformName}</button>
                                </div>
                            {/if}
                            <div style="display: flex; align-items: center;">
                                {#if allSupportedOS.length > 0}
                                    <p class="compat-note" style="margin-right: 0.5rem;">{$t('game_page.supported_on')}</p>
                                    {#if hasAnyOS}
                                        <div class="platform-icons">
                                            {#if hasWindows}
                                                <img src="/icon_windows.png" alt="Windows" title="Windows" class="platform-icon-img" />
                                            {/if}
                                            {#if hasMac}
                                                <img src="/icon_macos.png" alt="macOS" title="macOS" class="platform-icon-img" />
                                            {/if}
                                            {#if hasLinux}
                                                <img src="/icon_linux.png" alt="Linux" title="Linux" class="platform-icon-img" />
                                            {/if}
                                        </div>
                                    {/if}
                                {/if}
                            </div>
                        </div>
                    </div>

                    <div class="main-info">
                        {#if currentGameId}
                            <PluginArea name="library.game.bottom" context={{ gameId: currentGameId }} />
                            <PluginSlot name="gamePanel" context={{ gameId: currentGameId, view: 'library' }} />
                            <CommentsSection targetUUID={currentGameId} />
                        {/if}
                    </div>
                </div>
            {/if}
        </div>
    </main>
</div>

{#if showSaveGameManager && owningGameId}
    <SaveManager
            gameId={currentGameId}
            gameTitle={game?.title ?? ''}
            {owningGameId}
            jwt={jwtToken}
            {serverUrl}
            onClose={() => (showSaveGameManager = false)}
            onSynced={(report) => (lastSaveReport = report)}
    />
{/if}

{#if manualConflicts}
    <SaveConflictDialog
            title={game?.title ?? ''}
            conflicts={manualConflicts}
            allowSkip={false}
            confirmLabel={$t('saves.apply_decisions')}
            onDecide={(decisions) => {
                manualConflicts = null;
                void handleManualSync(decisions);
            }}
            onCancel={() => (manualConflicts = null)}
    />
{/if}

{#if showImportDialog}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <div class="modal-overlay" onclick={() => showImportDialog = false}>
        <div class="conflict-modal import-modal" onclick={(e) => e.stopPropagation()}>
            <h2>{$t('game_page.import_title')}</h2>
            <p class="conflict-description">{$t('game_page.import_hint', { values: { title: game?.title ?? '' } })}</p>

            <div class="import-folder">
                <button class="btn-action" onclick={chooseImportFolder} disabled={importChecking}>
                    {$t('game_page.import_choose')}
                </button>
                <span class="import-path" title={importDir}>{importDir || $t('game_page.import_no_folder')}</span>
            </div>

            {#if importChecking}
                <p class="import-status">{$t('game_page.import_checking')}</p>
            {:else if importCheckError}
                <p class="import-status error">{importCheckError}</p>
            {:else if importCheck && importCheck.missing > 0}
                <p class="import-status error">
                    {$t('game_page.import_missing', { values: { missing: importCheck.missing, chunks: importCheck.chunks, first: importCheck.firstMissing ?? '' } })}
                </p>
            {:else if importCheck}
                <p class="import-status ok">
                    {$t('game_page.import_found', { values: { chunks: importCheck.chunks, size: (importCheck.totalMb / 1024).toFixed(2) } })}
                </p>
            {/if}

            <label class="import-delete">
                <input type="checkbox" bind:checked={importDelete} />
                <span>{$t('game_page.import_delete')}</span>
            </label>
            {#if importDelete}
                <p class="import-warning" role="alert">{$t('game_page.import_delete_warning')}</p>
            {/if}

            <div class="import-actions">
                <button class="btn-cancel" onclick={() => showImportDialog = false}>{$t('common.cancel')}</button>
                <button
                        class="btn-action primary"
                        disabled={!importCheck || importCheck.missing > 0 || importChecking}
                        onclick={startImport}
                >
                    {$t('game_page.import_start')}
                </button>
            </div>
        </div>
    </div>
{/if}


{#if remotePlayPromptDevice}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <div class="modal-overlay" onclick={() => remotePlayPromptDevice = null}>
        <div class="conflict-modal" onclick={(e) => e.stopPropagation()}>
            <h2>{$t('game_page.remote_play.already_running_title', { values: { device: remotePlayPromptDevice.deviceName } })}</h2>
            <p class="conflict-description">
                {$t('game_page.remote_play.already_running_desc')}
            </p>
            <div style="display: flex; gap: 12px; justify-content: center; margin: 20px 0 0; flex-wrap: wrap;">
                <button class="btn-action primary" style="background: #10b981;" onclick={() => remotePlayPromptDevice && triggerRemotePlaySession(remotePlayPromptDevice, 'attach')}>
                    {$t('game_page.remote_play.stream_anyway')}
                </button>
                <button class="btn-cancel" onclick={() => remotePlayPromptDevice = null}>{$t('common.cancel')}</button>
            </div>
        </div>
    </div>
{/if}

{#if confirmingUninstall}
    <ConfirmDialog
            title={$t('game_page.uninstall')}
            message={$t('game_page.confirm_uninstall')}
            confirmLabel={$t('game_page.uninstall')}
            danger={true}
            onConfirm={handleUninstall}
            onCancel={() => (confirmingUninstall = false)}
    />
{/if}
