<script lang="ts">
    import '#lib/styles/runtime.css';
    import GlobalSaves from '#lib/components/GlobalSaves.svelte';
    import { askConfirm, showAlert } from '#lib/dialogs.ts';
    import { onMount } from 'svelte';
    import { SvelteSet } from 'svelte/reactivity';
    import { t } from '#lib/i18n-helper.ts';
    import { getAuthToken } from '#lib/api.ts';
    import { downloadStore } from '#lib/stores/downloadStore.ts';
    import { installedRuntimes, localExecutors, refreshLibrary } from '#lib/stores/libraryStore.ts';
    import {
        executorMissingRuntimes,
        saveLocalExecutor,
        syncAllExecutorsFromServer,
        syncExecutorFromServer
    } from '#lib/tauri/library.ts';
    import type { ExecutionPlan, ExecutionStep, GameExecutor, StepPhase } from '#lib/types.ts';

    let isSyncingAll = $state(false);
    // SvelteSet: a plain Set inside $state does not react to add/delete, so "Loading" stayed until the page
    // was left
    const syncingIds = new SvelteSet<string>();
    const preparingDownloadIds = new SvelteSet<string>();
    let editingExecutor = $state<GameExecutor | null>(null);
    let isSavingPlan = $state(false);

    // Editor state
    let envVars = $state<{ key: string; value: string }[]>([]);
    /**
     * The plan keeps a prefix folder per game, {PREFIX_PATH}.
     */
    let usesPrefix = $state(true);
    let runtimeInstallSteps = $state<ExecutionStep[]>([]);
    let gameInstallSteps = $state<ExecutionStep[]>([]);
    let gameStartSteps = $state<ExecutionStep[]>([]);
    let multiplayerLobbySteps = $state<ExecutionStep[]>([]);
    let gameCloseSteps = $state<ExecutionStep[]>([]);
    let gameUninstallSteps = $state<ExecutionStep[]>([]);
    let runtimeUninstallSteps = $state<ExecutionStep[]>([]);
    let expandedPhases = $state<Record<string, boolean>>({});

    const phases: { key: StepPhase; titleKey: string; descKey: string; badgeKey?: string }[] = [
        {
            key: 'ON_RUNTIME_INSTALL',
            titleKey: 'executors.phases.on_runtime_install_title',
            descKey: 'executors.phases.on_runtime_install_desc'
        },
        {
            key: 'ON_GAME_INSTALL',
            titleKey: 'executors.phases.on_game_install_title',
            descKey: 'executors.phases.on_game_install_desc'
        },
        {
            key: 'ON_GAME_START',
            titleKey: 'executors.phases.on_game_start_title',
            descKey: 'executors.phases.on_game_start_desc',
            badgeKey: 'executors.phases.on_game_start_badge'
        },
        {
            key: 'ON_MULTIPLAYER_LOBBY_CHANGE',
            titleKey: 'executors.phases.on_mp_change_title',
            descKey: 'executors.phases.on_mp_change_desc'
        },
        {
            key: 'ON_GAME_CLOSE',
            titleKey: 'executors.phases.on_game_close_title',
            descKey: 'executors.phases.on_game_close_desc'
        },
        {
            key: 'ON_GAME_UNINSTALL',
            titleKey: 'executors.phases.on_game_uninstall_title',
            descKey: 'executors.phases.on_game_uninstall_desc'
        },
        {
            key: 'ON_RUNTIME_UNINSTALL',
            titleKey: 'executors.phases.on_runtime_uninstall_title',
            descKey: 'executors.phases.on_runtime_uninstall_desc'
        }
    ];

    let localInstalledRuntimeIds = $derived(new Set(Object.keys($installedRuntimes)));

    let pendingRuntimeIds = $derived(
        new Set(
            $downloadStore
                .filter(item => item.kind === 'runtime' && item.status !== 'completed' && item.status !== 'error')
                .map(item => item.id)
        )
    );

    /**
     * Runtimes of an executor not installed or not set up for it, its ON_RUNTIME_INSTALL steps did not run for them
     * @param exec: GameExecutor executor
     * @return string[] Runtime ids
     */
    function missingRuntimeIds(exec: GameExecutor): string[] {
        return exec.runtimesToSetUp ?? [];
    }

    let linuxExecutors = $derived(
        Object.values($localExecutors).filter(
            (ex) => !ex.hostOs || ex.hostOs.toUpperCase() === 'LINUX'
        )
    );

    /**
     * Path placeholders of the runtimes
     * @param exec: GameExecutor | null executor
     * @return string[] Placeholders
     */
    function getRuntimePathPlaceholders(exec: GameExecutor | null): string[] {
        if (!exec || exec.operatorType !== 'CompatibilityRuntimeOperator') return [];
        return (exec.runtimeIds ?? []).map((_, idx) => `{RUNTIME_PATH_${idx}}`);
    }

    /**
     * Placeholders of downloaded parts
     * @param exec: GameExecutor | null executor
     * @return string[] Placeholders
     */
    function getDownloadedEntityPlaceholders(exec: GameExecutor | null): string[] {
        if (!exec || exec.operatorType !== 'CompatibilityRuntimeOperator') return [];
        return (exec.runtimeIds ?? []).map((_, idx) => `{DOWNLOADED_ENTITY_${idx}}`);
    }

    /**
     * Without a prefix, {PREFIX_PATH} does not exist
     * @param placeholders: string[]
     * @return string[]
     */
    function withPrefixSetting(placeholders: string[]): string[] {
        return usesPrefix ? placeholders : placeholders.filter((p) => p !== '{PREFIX_PATH}');
    }

    /**
     * Placeholders of the env vars
     * @param exec: GameExecutor | null executor
     * @return string[] Placeholders
     */
    function getEnvPlaceholders(exec: GameExecutor | null): string[] {
        return withPrefixSetting([
            '{GAME_EXE}',
            '{EXE_DIR}',
            '{GAME_DIR}',
            '{PREFIX_PATH}',
            '{LAUNCH_OPTIONS}',
            '{USERNAME}',
            '{USER_ID}',
            '{VIRTUAL_IP}',
            '{VIRTUAL_BROADCAST}',
            '{LOBBY_NAME}',
            '{LOBBY_HOST_IP}',
            '{USERNAME_<min>_<max>_"<forbidden>"_"<fill>"}',
            '{FREAM_BRIDGE}',
            ...getRuntimePathPlaceholders(exec)
        ]);
    }

    /**
     * Placeholders of a phase with the prefix setting
     * @param phase: StepPhase phase
     * @param exec: GameExecutor | null executor
     * @return string[] Placeholders
     */
    function getPhasePlaceholders(phase: StepPhase, exec: GameExecutor | null): string[] {
        return withPrefixSetting(getAllPhasePlaceholders(phase, exec));
    }

    /**
     * All placeholders of a phase
     * @param phase: StepPhase phase
     * @param exec: GameExecutor | null executor
     * @return string[] Placeholders
     */
    function getAllPhasePlaceholders(phase: StepPhase, exec: GameExecutor | null): string[] {
        const rtPaths = getRuntimePathPlaceholders(exec);
        switch (phase) {
            case 'ON_RUNTIME_INSTALL':
                return [...rtPaths, ...getDownloadedEntityPlaceholders(exec)];
            case 'ON_RUNTIME_UNINSTALL':
                return [...rtPaths];
            case 'ON_GAME_INSTALL':
            case 'ON_GAME_UNINSTALL':
                return [
                    '{GAME_EXE}',
                    '{EXE_DIR}',
                    '{GAME_DIR}',
                    '{PREFIX_PATH}',
                    '{LAUNCH_OPTIONS}',
                    '{USER_ID}',
                    ...rtPaths
                ];
            case 'ON_MULTIPLAYER_LOBBY_CHANGE':
                return [
                    '{GAME_EXE}',
                    '{EXE_DIR}',
                    '{GAME_DIR}',
                    '{PREFIX_PATH}',
                    '{USERNAME}',
                    '{USER_ID}',
                    '{VIRTUAL_IP}',
                    '{VIRTUAL_BROADCAST}',
                    '{LOBBY_NAME}',
                    '{LOBBY_HOST_IP}',
                    '{LOBBY_LIST_IP_"\\n"}',
                    ...rtPaths
                ];
            case 'ON_GAME_START':
            case 'ON_GAME_CLOSE':
                return [
                    '{GAME_EXE}',
                    '{EXE_DIR}',
                    '{GAME_DIR}',
                    '{PREFIX_PATH}',
                    '{LAUNCH_OPTIONS}',
                    '{USERNAME}',
                    '{USER_ID}',
                    '{VIRTUAL_IP}',
                    '{VIRTUAL_BROADCAST}',
                    '{LOBBY_NAME}',
                    '{LOBBY_HOST_IP}',
                    '{USERNAME_<min>_<max>_"<forbidden>"_"<fill>"}',
                    '{FREAM_BRIDGE}',
                    '{LOBBY_LIST_IP_"\\n"}',
                    ...rtPaths
                ];
        }
    }

    onMount(async () => {
        await refreshLibrary();
        if (Object.keys($localExecutors).length === 0) {
            await handleSyncAll(false);
        }
    });

    /**
     * Loads all executors from the server
     * @param forceOverwrite: boolean replace local changes
     */
    async function handleSyncAll(forceOverwrite: boolean) {
        if (isSyncingAll) return;
        if (forceOverwrite && !(await askConfirm($t('executors.sync_all'), $t('executors.confirm_sync_all'), $t('executors.sync_all')))) {
            return;
        }
        isSyncingAll = true;
        try {
            const token = getAuthToken() ?? '';
            await syncAllExecutorsFromServer(token, forceOverwrite);
            await refreshLibrary();
        } catch (err: any) {
            console.error('Could not sync executors from server:', err);
            void showAlert($t('common.error'), $t('executors.sync_error', { values: { error: String(err) } }), $t('common.close'));
        } finally {
            isSyncingAll = false;
        }
    }

    /**
     * Loads one executor from the server
     * @param id: string executor id
     * @param name: string shown name
     */
    async function handleSyncSingle(id: string, name: string) {
        if (syncingIds.has(id)) return;
        const confirmed = await askConfirm(
            $t('executors.sync_from_server'),
            $t('executors.confirm_sync_single', { values: { name } }),
            $t('executors.sync_from_server')
        );
        if (!confirmed) return;
        syncingIds.add(id);
        try {
            const token = getAuthToken() ?? '';
            await syncExecutorFromServer(id, token);
            await refreshLibrary();
        } catch (err: any) {
            console.error(`Could not sync executor ${id}:`, err);
            void showAlert($t('common.error'), $t('executors.sync_error', { values: { error: String(err) } }), $t('common.close'));
        } finally {
            syncingIds.delete(id);
        }
    }

    /**
     * Downloads the executor: its execution plan from the server, unless edited locally and every runtime it
     * needs, the plan comes first because its ON_RUNTIME_INSTALL steps set the runtimes up after the download
     * @param exec: GameExecutor
     */
    async function handleDownload(exec: GameExecutor) {
        preparingDownloadIds.add(exec.id);
        try {
            const token = getAuthToken() ?? '';
            if (!exec.isLocalOverride) {
                await syncExecutorFromServer(exec.id, token);
                await refreshLibrary();
            }
            const missing = await executorMissingRuntimes(exec.id, token);
            // archiveType "" = a file without extension, e.g. a single binary, only null means no file
            const unavailable = missing.filter(m => !m.downloadUrl || m.archiveType == null);
            if (unavailable.length > 0) {
                void showAlert($t('common.error'), $t('executors.download_unavailable', {
                    values: { runtimes: unavailable.map(m => m.name || m.runtimeId).join(', ') }
                }), $t('common.close'));
            }
            for (const m of missing) {
                if (!m.downloadUrl || m.archiveType == null || pendingRuntimeIds.has(m.runtimeId)) continue;
                downloadStore.enqueueRuntime({
                    runtimeId: m.runtimeId,
                    runtimeName: m.name || m.version,
                    runtimeKind: m.kind,
                    version: m.version,
                    title: `${m.name || m.kind.toUpperCase()} (${m.version})`,
                    downloadUrl: m.downloadUrl,
                    archiveType: m.archiveType
                });
            }
        } catch (err: any) {
            console.error(`Could not download executor ${exec.id}:`, err);
            void showAlert($t('common.error'), $t('executors.download_error', { values: { error: String(err) } }), $t('common.close'));
        } finally {
            preparingDownloadIds.delete(exec.id);
        }
    }

    /**
     * Opens the plan editor
     * @param executor: GameExecutor executor
     */
    function openEditor(executor: GameExecutor) {
        editingExecutor = JSON.parse(JSON.stringify(executor));
        const plan: ExecutionPlan = editingExecutor?.executionPlan ?? {
            environmentVariables: {},
            steps: []
        };

        usesPrefix = plan.usesPrefix ?? true;
        envVars = plan.environmentVariables
            ? Object.entries(plan.environmentVariables).map(([key, value]) => ({ key, value }))
            : [];

        const allSteps = (plan.steps ?? []).map((s) => ({
            ...s,
            workingDirectory: s.workingDirectory ?? null,
            content: s.content ?? null,
            runOn: s.runOn ?? 'ALWAYS',
            background: s.background ?? false
        }));

        runtimeInstallSteps = allSteps.filter((s) => s.phase === 'ON_RUNTIME_INSTALL');
        gameInstallSteps = allSteps.filter((s) => s.phase === 'ON_GAME_INSTALL');
        gameStartSteps = allSteps.filter((s) => s.phase === 'ON_GAME_START');
        multiplayerLobbySteps = allSteps.filter((s) => s.phase === 'ON_MULTIPLAYER_LOBBY_CHANGE');
        gameCloseSteps = allSteps.filter((s) => s.phase === 'ON_GAME_CLOSE');
        gameUninstallSteps = allSteps.filter((s) => s.phase === 'ON_GAME_UNINSTALL');
        runtimeUninstallSteps = allSteps.filter((s) => s.phase === 'ON_RUNTIME_UNINSTALL');

        expandedPhases = {
            ON_RUNTIME_INSTALL: runtimeInstallSteps.length > 0,
            ON_GAME_INSTALL: gameInstallSteps.length > 0,
            ON_GAME_START: gameStartSteps.length > 0,
            ON_MULTIPLAYER_LOBBY_CHANGE: multiplayerLobbySteps.length > 0,
            ON_GAME_CLOSE: gameCloseSteps.length > 0,
            ON_GAME_UNINSTALL: gameUninstallSteps.length > 0,
            ON_RUNTIME_UNINSTALL: runtimeUninstallSteps.length > 0
        };
    }

    /**
     * Closes the editor
     */
    function closeEditor() {
        editingExecutor = null;
    }

    /**
     * Steps of a phase
     * @param phase: StepPhase phase
     * @return ExecutionStep[] Steps
     */
    function getStepsForPhase(phase: StepPhase): ExecutionStep[] {
        switch (phase) {
            case 'ON_RUNTIME_INSTALL': return runtimeInstallSteps;
            case 'ON_GAME_INSTALL': return gameInstallSteps;
            case 'ON_GAME_START': return gameStartSteps;
            case 'ON_MULTIPLAYER_LOBBY_CHANGE': return multiplayerLobbySteps;
            case 'ON_GAME_CLOSE': return gameCloseSteps;
            case 'ON_GAME_UNINSTALL': return gameUninstallSteps;
            case 'ON_RUNTIME_UNINSTALL': return runtimeUninstallSteps;
        }
    }

    /**
     * Opens or closes a phase
     * @param phase: string phase
     */
    function togglePhase(phase: string) {
        expandedPhases[phase] = !expandedPhases[phase];
    }

    /**
     * Adds an env var
     */
    function addEnvVar() {
        envVars.push({ key: '', value: '' });
    }

    /**
     * Removes an env var
     * @param index: number index
     */
    function removeEnvVar(index: number) {
        envVars.splice(index, 1);
    }

    /**
     * Adds a step
     * @param phase: StepPhase phase
     */
    function addStep(phase: StepPhase) {
        const newStep: ExecutionStep = {
            phase,
            type: phase === 'ON_GAME_START' ? 'EXECUTE_COMMAND' : (phase === 'ON_RUNTIME_INSTALL' ? 'UNPACK_ARCHIVE' : 'CREATE_DIRECTORY'),
            commandOrPath: phase === 'ON_RUNTIME_INSTALL' ? '{DOWNLOADED_ENTITY_0}' : '',
            workingDirectory: phase === 'ON_GAME_START' ? '{EXE_DIR}' : null,
            content: null,
            runOn: 'ALWAYS',
            background: false
        };
        getStepsForPhase(phase).push(newStep);
        expandedPhases[phase] = true;
    }

    /**
     * Removes a step
     * @param phase: StepPhase phase
     * @param index: number index
     */
    function removeStep(phase: StepPhase, index: number) {
        getStepsForPhase(phase).splice(index, 1);
    }

    /**
     * Moves a step up or down
     * @param phase: StepPhase phase
     * @param index: number index
     * @param direction: -1 | 1 -1 up, 1 down
     */
    function moveStep(phase: StepPhase, index: number, direction: -1 | 1) {
        const list = getStepsForPhase(phase);
        const target = index + direction;
        if (target < 0 || target >= list.length) return;
        const temp = list[index];
        list[index] = list[target];
        list[target] = temp;
    }

    /**
     * Saves the edited plan
     */
    async function saveEditedPlan() {
        if (!editingExecutor) return;
        isSavingPlan = true;

        try {
            const envMap: Record<string, string> = {};
            for (const item of envVars) {
                if (item.key.trim()) {
                    envMap[item.key.trim()] = item.value;
                }
            }

            const normalize = (steps: ExecutionStep[], phase: StepPhase): ExecutionStep[] =>
                steps.map((step) => ({
                    phase,
                    type: step.type,
                    commandOrPath: step.commandOrPath,
                    workingDirectory: step.workingDirectory || null,
                    content: step.type === 'CREATE_TEXT_FILE' ? (step.content ?? '') : null,
                    runOn: step.runOn ?? 'ALWAYS',
                    background: phase === 'ON_GAME_START' && step.type === 'EXECUTE_COMMAND' && !!step.background
                }));

            const updatedPlan: ExecutionPlan = {
                environmentVariables: envMap,
                usesPrefix,
                steps: [
                    ...normalize(runtimeInstallSteps, 'ON_RUNTIME_INSTALL'),
                    ...normalize(gameInstallSteps, 'ON_GAME_INSTALL'),
                    ...normalize(gameStartSteps, 'ON_GAME_START'),
                    ...normalize(multiplayerLobbySteps, 'ON_MULTIPLAYER_LOBBY_CHANGE'),
                    ...normalize(gameCloseSteps, 'ON_GAME_CLOSE'),
                    ...normalize(gameUninstallSteps, 'ON_GAME_UNINSTALL'),
                    ...normalize(runtimeUninstallSteps, 'ON_RUNTIME_UNINSTALL')
                ]
            };

            const updatedExecutor: GameExecutor = {
                ...editingExecutor,
                executionPlan: updatedPlan,
                isLocalOverride: true
            };

            await saveLocalExecutor(editingExecutor.id, updatedExecutor);
            await refreshLibrary();
            closeEditor();
        } catch (err: any) {
            console.error('Failed to save local execution plan:', err);
            void showAlert($t('common.error'), $t('executors.save_error', { values: { error: String(err) } }), $t('common.close'));
        } finally {
            isSavingPlan = false;
        }
    }
</script>

<div class="page-container runtime-view">
    <div class="page-header">
        <div class="header-left">
            <a href="/screens/settings" class="back-link">{$t('common.back')}</a>
            <h2>{$t('executors.title')}</h2>
        </div>

        <div style="display: flex; gap: 10px; align-items: center;">
            <a href="/screens/settings/runtime" class="btn-action" style="text-decoration: none; background: #2a2c33;">
                {$t('executors.manage_runtimes')}
            </a>
            <button
                    class="btn-action"
                    style="background: #2a475e; color: #66c0f4;"
                    disabled={isSyncingAll}
                    onclick={() => handleSyncAll(true)}
            >
                {isSyncingAll ? $t('executors.syncing_all') : $t('executors.sync_all')}
            </button>
        </div>
    </div>

    <section class="info-section settings-section">
        <h2>
            {$t('executors.available_linux', { values: { count: linuxExecutors.length } })}
        </h2>

        <div class="settings-list">
            {#if linuxExecutors.length === 0}
                <p class="empty-state">{$t('executors.empty')}</p>
            {/if}

            {#each linuxExecutors as exec (exec.id)}
                {@const missingIds = missingRuntimeIds(exec)}
                {@const isDownloading = missingIds.some(id => pendingRuntimeIds.has(id))}
                <div class="setting-row" style="align-items: flex-start;">
                    <div class="setting-label" style="display: flex; flex-direction: column; align-items: flex-start; gap: 6px;">
                        <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap;">
                            <span class="runtime-version" style="font-weight: 600; font-size: 1rem;">{exec.name}</span>
                            <span class="runtime-kind">
                                {exec.operatorType === 'CompatibilityRuntimeOperator'
                                    ? $t('executors.type_compatibility')
                                    : $t('executors.type_native')}
                            </span>
                            {#if exec.tag}
                                <span class="runtime-kind" style="background: rgba(102, 192, 244, 0.15); color: #66c0f4;">
                                    {exec.tag}
                                </span>
                            {/if}
                            {#if exec.isLocalOverride}
                                <span class="runtime-kind" style="background: rgba(245, 158, 11, 0.15); color: #fbbf24;">
                                    {$t('executors.badge_local_override')}
                                </span>
                            {/if}
                        </div>

                        {#if exec.runtimeIds && exec.runtimeIds.length > 0}
                            <div style="display: flex; gap: 8px; flex-wrap: wrap; margin-top: 4px;">
                                {#each exec.runtimeIds as rId, idx}
                                    {@const rName = exec.runtimeNames?.[idx] ?? rId}
                                    {@const isInstalled = localInstalledRuntimeIds.has(rId)}
                                    {@const isReady = isInstalled && !missingIds.includes(rId)}
                                    <span style="font-size: 0.78rem; font-family: monospace; padding: 2px 8px; border-radius: 4px; background: #14171d; color: #d1d5db; border: 1px solid rgba(255, 255, 255, 0.1);">
                                        &#123;RUNTIME_PATH_{idx}&#125;: {rName} ({isReady ? $t('executors.runtime_installed') : isInstalled ? $t('executors.runtime_not_set_up') : $t('executors.runtime_missing')})
                                    </span>
                                {/each}
                            </div>
                        {/if}
                    </div>

                    <div class="setting-control" style="display: flex; gap: 8px; flex-shrink: 0;">
                        {#if missingIds.length > 0}
                            <button
                                    class="btn-action"
                                    disabled={isDownloading || preparingDownloadIds.has(exec.id)}
                                    onclick={() => handleDownload(exec)}
                                    title={$t('executors.download_title')}
                            >
                                {#if preparingDownloadIds.has(exec.id)}
                                    {$t('runtime.syncing')}
                                {:else if isDownloading}
                                    {$t('executors.downloading')}
                                {:else}
                                    {$t('executors.download')}
                                {/if}
                            </button>
                        {/if}
                        <button
                                class="btn-action"
                                onclick={() => openEditor(exec)}
                        >
                            {$t('executors.edit_plan')}
                        </button>
                        <button
                                class="btn-action"
                                style="background: #2a475e; color: #66c0f4;"
                                disabled={syncingIds.has(exec.id)}
                                onclick={() => handleSyncSingle(exec.id, exec.name)}
                                title={$t('runtime.sync')}
                        >
                            {syncingIds.has(exec.id) ? $t('runtime.syncing') : $t('executors.sync_from_server')}
                        </button>
                    </div>
                </div>
            {/each}
        </div>
    </section>

    <section class="info-section settings-section">
        <GlobalSaves />
    </section>
</div>

{#if editingExecutor}
    <div
            class="modal-overlay"
            role="button"
            tabindex="0"
            onclick={(e) => { if (e.target === e.currentTarget) closeEditor(); }}
            onkeydown={(e) => e.key === 'Escape' && closeEditor()}
    >
        <div class="modal-content plan-editor-modal">
            <div class="modal-header">
                <h3>{$t('executors.modal_title', { values: { name: editingExecutor.name } })}</h3>
                <button class="btn-close" onclick={closeEditor}>✕</button>
            </div>

            <div class="modal-results">
                <div class="plan-editor-scroll-content">
                    <div class="plan-section-box">
                        <label style="display: flex; gap: 10px; align-items: flex-start; cursor: pointer;">
                            <input type="checkbox" bind:checked={usesPrefix} style="margin-top: 3px;" />
                            <span>
                                <span style="display: block; color: #fff; font-weight: 600;">{$t('executors.uses_prefix')}</span>
                                <span style="display: block; font-size: 0.82rem; color: #8f98a0; margin-top: 2px;">{$t('executors.uses_prefix_hint')}</span>
                            </span>
                        </label>
                    </div>

                    <div class="plan-section-box">
                        <div style="display: flex; justify-content: space-between; align-items: center; margin-bottom: 12px;">
                            <h4 style="margin: 0; color: #fff;">{$t('executors.env_vars_title')}</h4>
                            <button class="btn-action" onclick={addEnvVar}>{$t('executors.add_env_var')}</button>
                        </div>

                        <div class="plan-placeholders-box" style="margin-bottom: 12px;">
                            <strong style="color: #d1d5db;">{$t('executors.placeholders_label')}</strong>
                            {getEnvPlaceholders(editingExecutor).join(' ')}
                        </div>

                        {#if envVars.length === 0}
                            <p style="font-size: 0.82rem; color: #6b7280; margin: 0;">{$t('executors.env_vars_empty')}</p>
                        {:else}
                            <div style="display: flex; flex-direction: column; gap: 8px;">
                                {#each envVars as env, index}
                                    <div class="plan-step-row">
                                        <input
                                                type="text"
                                                class="form-input"
                                                style="width: 34%; min-width: 140px; padding: 8px;"
                                                placeholder={$t('executors.env_key_placeholder')}
                                                bind:value={env.key}
                                        />
                                        <span style="color: #9ca3af; flex-shrink: 0;">=</span>
                                        <input
                                                type="text"
                                                class="form-input"
                                                style="flex: 1; min-width: 0; padding: 8px;"
                                                placeholder={$t('executors.env_val_placeholder')}
                                                bind:value={env.value}
                                        />
                                        <button class="btn-action btn-remove" style="flex-shrink: 0;" onclick={() => removeEnvVar(index)}>✕</button>
                                    </div>
                                {/each}
                            </div>
                        {/if}
                    </div>

                    {#each phases.filter(p => editingExecutor?.operatorType === 'CompatibilityRuntimeOperator' || (p.key !== 'ON_RUNTIME_INSTALL' && p.key !== 'ON_RUNTIME_UNINSTALL')) as phaseInfo}
                        {@const phaseSteps = getStepsForPhase(phaseInfo.key)}
                        {@const isExpanded = expandedPhases[phaseInfo.key]}
                        {@const phasePlaceholders = getPhasePlaceholders(phaseInfo.key, editingExecutor)}
                        <div class="plan-phase-card" class:launch-phase={phaseInfo.key === 'ON_GAME_START'}>
                            <!-- svelte-ignore a11y_click_events_have_key_events -->
                            <!-- svelte-ignore a11y_no_static_element_interactions -->
                            <div
                                    class="plan-phase-header"
                                    role="button"
                                    tabindex="0"
                                    onclick={() => togglePhase(phaseInfo.key)}
                            >
                                <div>
                                    <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap;">
                                        <span style="color: #66c0f4; font-size: 0.85rem;">{isExpanded ? '▼' : '▶'}</span>
                                        <strong style="color: #fff; font-size: 0.95rem;">{$t(phaseInfo.titleKey)}</strong>
                                        {#if phaseInfo.badgeKey}
                                            <span class="runtime-kind" style="background: rgba(102, 192, 244, 0.15); color: #66c0f4;">
                                                {$t(phaseInfo.badgeKey)}
                                            </span>
                                        {/if}
                                        {#if phaseSteps.length > 0}
                                            <span class="runtime-kind">{phaseSteps.length}</span>
                                        {/if}
                                    </div>
                                    <div style="font-size: 0.78rem; color: #9ca3af; margin-top: 3px;">{$t(phaseInfo.descKey)}</div>
                                </div>
                                <button
                                        class="btn-action"
                                        style="flex-shrink: 0;"
                                        onclick={(e) => { e.stopPropagation(); addStep(phaseInfo.key); }}
                                >
                                    {$t('executors.add_step')}
                                </button>
                            </div>

                            {#if isExpanded}
                                <div class="plan-phase-body">
                                    {#if phasePlaceholders.length > 0}
                                        <div class="plan-placeholders-box">
                                            <strong style="color: #d1d5db;">{$t('executors.placeholders_label')}</strong>
                                            {phasePlaceholders.join(' ')}
                                        </div>
                                    {/if}

                                    {#if phaseSteps.length === 0}
                                        <p style="font-size: 0.82rem; color: #6b7280; margin: 0;">{$t('executors.steps_empty')}</p>
                                    {:else}
                                        {#each phaseSteps as step, index}
                                            <div class="plan-step-card">
                                                <div class="plan-step-row">
                                                    <span style="flex-shrink: 0; min-width: 1.6em; text-align: right; color: #8f98a0; font-family: monospace; font-size: 0.82rem;">{index + 1}</span>
                                                    <select class="form-input" style="width: 210px; flex-shrink: 0; padding: 8px;" bind:value={step.type}>
                                                        <option value="CREATE_DIRECTORY">{$t('executors.step_type_create_dir')}</option>
                                                        <option value="DELETE_DIRECTORY">{$t('executors.step_type_delete_dir')}</option>
                                                        <option value="EXECUTE_COMMAND">{$t('executors.step_type_exec_cmd')}</option>
                                                        <option value="INSTALL_REDISTRIBUTABLE">{$t('executors.step_type_install_redist')}</option>
                                                        <option value="UNPACK_ARCHIVE">{$t('executors.step_type_unpack')}</option>
                                                        <option value="CREATE_TEXT_FILE">{$t('executors.step_type_create_txt')}</option>
                                                    </select>

                                                    <input
                                                            type="text"
                                                            class="form-input"
                                                            style="flex: 1; min-width: 0; padding: 8px; font-family: monospace; font-size: 0.82rem;"
                                                            placeholder={step.type === 'CREATE_TEXT_FILE'
                                                            ? $t('executors.path_file_placeholder')
                                                            : $t('executors.path_cmd_placeholder')}
                                                            bind:value={step.commandOrPath}
                                                    />

                                                    {#if step.type !== 'CREATE_TEXT_FILE'}
                                                        <input
                                                                type="text"
                                                                class="form-input"
                                                                style="width: 150px; flex-shrink: 0; padding: 8px; font-family: monospace; font-size: 0.82rem;"
                                                                placeholder={phaseInfo.key === 'ON_RUNTIME_INSTALL' || phaseInfo.key === 'ON_RUNTIME_UNINSTALL'
                                                                ? 'WorkDir ({RUNTIME_PATH_0})'
                                                                : $t('executors.workdir_placeholder')}
                                                                bind:value={step.workingDirectory}
                                                        />
                                                    {/if}

                                                    <div class="plan-step-actions">
                                                        <button class="btn-action" disabled={index === 0} onclick={() => moveStep(phaseInfo.key, index, -1)}>↑</button>
                                                        <button class="btn-action" disabled={index === phaseSteps.length - 1} onclick={() => moveStep(phaseInfo.key, index, 1)}>↓</button>
                                                        <button class="btn-action btn-remove" onclick={() => removeStep(phaseInfo.key, index)}>✕</button>
                                                    </div>
                                                </div>

                                                <div style="display: flex; flex-wrap: wrap; gap: 6px 18px; align-items: center; font-size: 0.8rem; color: #8f98a0;">
                                                    <label style="display: flex; gap: 6px; align-items: center;">
                                                        <span>{$t('executors.run_on')}</span>
                                                        <select class="form-input" style="padding: 4px 6px; font-size: 0.8rem;" bind:value={step.runOn}>
                                                            <option value="ALWAYS">{$t('executors.run_on_always')}</option>
                                                            <option value="IN_LOBBY">{$t('executors.run_on_in_lobby')}</option>
                                                            <option value="NO_LOBBY">{$t('executors.run_on_no_lobby')}</option>
                                                            <option value="LOBBY_HOST">{$t('executors.run_on_lobby_host')}</option>
                                                            <option value="LOBBY_GUEST">{$t('executors.run_on_lobby_guest')}</option>
                                                        </select>
                                                    </label>
                                                    {#if phaseInfo.key === 'ON_GAME_START' && step.type === 'EXECUTE_COMMAND'}
                                                        <label style="display: flex; gap: 6px; align-items: center; cursor: pointer;" title={$t('executors.background_hint')}>
                                                            <input type="checkbox" bind:checked={step.background} />
                                                            <span>{$t('executors.background')}</span>
                                                        </label>
                                                    {/if}
                                                </div>

                                                {#if step.type === 'CREATE_TEXT_FILE'}
                                                    <textarea
                                                            rows="2"
                                                            class="form-input"
                                                            style="padding: 8px; font-family: monospace; font-size: 0.82rem;"
                                                            placeholder={$t('executors.txt_content_placeholder')}
                                                            bind:value={step.content}
                                                    ></textarea>
                                                {/if}
                                            </div>
                                        {/each}
                                    {/if}
                                </div>
                            {/if}
                        </div>
                    {/each}
                </div>
            </div>

            <div class="modal-footer">
                <button class="btn-action" style="background: #2a2c33;" onclick={closeEditor}>{$t('common.cancel')}</button>
                <button class="btn-action" disabled={isSavingPlan} onclick={saveEditedPlan}>
                    {isSavingPlan ? $t('common.saving') : $t('executors.save_local')}
                </button>
            </div>
        </div>
    </div>
{/if}
