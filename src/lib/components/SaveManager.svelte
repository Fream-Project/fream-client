<script lang="ts">
    import { t } from 'svelte-i18n';
    import { onMount } from 'svelte';
    import {
        listSaveEntries,
        syncSavegames,
        restoreSaveVersion,
        applySaveVersion,
        openSaveEntry
    } from '#lib/tauri/library.ts';
    import { ensureLocalDevice } from '#lib/api/devices.ts';
    import SaveConflictDialog from '#lib/components/SaveConflictDialog.svelte';
    import { askConfirm, dialogQueue, showAlert } from '#lib/dialogs.ts';
    import { bindingText, entryErrorText, statusText } from '#lib/saveTexts.ts';
    import type {
        CloudSaveVersion,
        EntrySyncResult,
        EntrySyncStatus,
        SaveEntryInfo,
        SaveResolution,
        SyncReport
    } from '#lib/types.ts';

    /**
     * Save entries of a game, where each lies, who shares it and its cloud versions
     * Restore, take over from another device, delete, sync by hand with conflict choices
     * Also shows cloud archives no entry uses any more
     */
    let {
        gameId,
        gameTitle,
        owningGameId,
        jwt,
        serverUrl,
        onClose,
        onSynced
    }: {
        gameId: string;
        gameTitle: string;
        owningGameId: string;
        jwt: string;
        serverUrl: string;
        onClose: () => void;
        /**
         * After every sync, to update the status on the game page
         */
        onSynced?: (report: SyncReport) => void;
    } = $props();

    let entries = $state<SaveEntryInfo[]>([]);
    let versions = $state<CloudSaveVersion[]>([]);
    let lastStatus = $state<Record<string, EntrySyncStatus>>({});
    let loading = $state(true);
    let busy = $state(false);
    let loadError = $state('');
    let actionError = $state('');
    let myDeviceId = $state('');
    let expandedOthers = $state<Record<string, boolean>>({});
    let conflicts = $state<EntrySyncResult[] | null>(null);

    onMount(() => {
        void ensureLocalDevice().then((d) => (myDeviceId = d.id)).catch(() => {});
        void reload();
    });

    /**
     * Save versions of the game
     * @return Promise<CloudSaveVersion[]> Versions
     */
    async function fetchVersions(): Promise<CloudSaveVersion[]> {
        const res = await fetch(
            `${serverUrl.replace(/\/$/, '')}/api/user/save-games?owningGameUUID=${encodeURIComponent(owningGameId)}`,
            { headers: { Authorization: `Bearer ${jwt}` } }
        );
        if (!res.ok) throw new Error(String(res.status));
        return res.json();
    }

    /**
     * Reloads entries and versions
     */
    async function reload() {
        loading = true;
        loadError = '';
        try {
            entries = await listSaveEntries(gameId);
        } catch (e) {
            loadError = String(e);
        }
        try {
            versions = await fetchVersions();
        } catch {
            loadError = loadError || $t('saves.versions_load_error');
        }
        loading = false;
    }

    /**
     * Version belongs to an entry
     * @param v: CloudSaveVersion version
     * @param entry: SaveEntryInfo entry
     * @param deviceId: string | null own device
     * @return boolean true if same archive
     */
    function sameArchive(v: CloudSaveVersion, entry: SaveEntryInfo, deviceId: string | null): boolean {
        const slot = entry.slot;
        return (
            !!slot &&
            v.binding === slot.binding &&
            (v.shareKey ?? null) === (slot.shareKey ?? null) &&
            v.entryName === slot.entryName &&
            (v.slotDeviceId ?? null) === deviceId
        );
    }

    /**
     * Versions of an entry
     * @param entry: SaveEntryInfo entry
     * @return CloudSaveVersion[] Versions
     */
    function ownVersions(entry: SaveEntryInfo): CloudSaveVersion[] {
        return versions.filter((v) => sameArchive(v, entry, entry.slot?.deviceId ?? null));
    }

    /**
     * Per-device entries: the versions of the same archive on the other devices
     * @param entry: SaveEntryInfo
     * @return CloudSaveVersion[]
     */
    function otherDeviceVersions(entry: SaveEntryInfo): CloudSaveVersion[] {
        if (!entry.perDevice || !entry.slot) return [];
        return versions.filter(
            (v) =>
                v.binding === entry.slot!.binding &&
                (v.shareKey ?? null) === (entry.slot!.shareKey ?? null) &&
                v.entryName === entry.slot!.entryName &&
                v.slotDeviceId !== null &&
                v.slotDeviceId !== entry.slot!.deviceId
        );
    }

    /**
     * Archives of this game, GAME / GROUP no current entry uses. GLOBAL ones are managed in the settings
     */
    const unused = $derived.by(() => {
        const used = (v: CloudSaveVersion) =>
            entries.some((e) => e.slot && sameArchive(v, e, e.slot.deviceId ?? null)) ||
            entries.some((e) => otherDeviceVersions(e).includes(v));
        const groups = new Map<string, CloudSaveVersion[]>();
        for (const v of versions) {
            if (v.binding === 'GLOBAL' || used(v)) continue;
            const key = `${v.binding}|${v.shareKey ?? ''}|${v.entryName}|${v.slotDeviceId ?? ''}`;
            groups.set(key, [...(groups.get(key) ?? []), v]);
        }
        return [...groups.values()];
    });

    /**
     * Device name of a version
     * @param v: CloudSaveVersion version
     * @return string Name
     */
    function deviceLabel(v: CloudSaveVersion): string {
        if (v.deviceId && v.deviceId === myDeviceId) return $t('saves.this_device');
        return v.deviceName || $t('saves.unknown_device');
    }

    /**
     * Date as text
     * @param value: string ISO date
     * @return string Text
     */
    function formatDate(value: string): string {
        const date = new Date(value);
        return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
    }

    /**
     * Shows the sync result
     * @param report: SyncReport report
     */
    function applyReport(report: SyncReport) {
        const next = { ...lastStatus };
        for (const result of report.entries) next[result.entry.name] = result.status;
        lastStatus = next;
        onSynced?.(report);
    }

    /**
     * Runs a sync action, busy meanwhile
     * @param action: () => Promise<SyncReport | void> action
     * @param done: string | null with a text: a notice shows the result, this text on success, the error otherwise
     */
    async function run(action: () => Promise<SyncReport | void>, done: string | null = null) {
        if (busy) return;
        busy = true;
        actionError = '';
        let failure: string | null = null;
        try {
            const report = await action();
            if (report) {
                applyReport(report);
                const open = report.entries.filter((r) => r.status.status === 'conflict' && !r.status.pending);
                if (open.length > 0) conflicts = open;
                // A restore or take over reports a failed download or upload of its entry here, it throws nothing
                const failed = report.entries.find((r) => r.status.status === 'error' || r.status.status === 'invalid');
                if (failed) failure = statusText($t, failed.status);
            }
            await reload();
        } catch (e) {
            failure = String(e);
        } finally {
            busy = false;
        }
        if (done === null) {
            if (failure) actionError = failure;
        } else if (failure) {
            void showAlert($t('common.error'), failure, $t('common.close'));
        } else {
            void showAlert($t('saves.done_title'), done, $t('common.close'));
        }
    }

    /**
     * Syncs now
     * @param resolutions: Record<string, SaveResolution> | null choice per conflict
     */
    function syncNow(resolutions: Record<string, SaveResolution> | null = null) {
        void run(() => syncSavegames(gameId, owningGameId, jwt, resolutions));
    }

    /**
     * Asks before restoring a version
     * @param entry: SaveEntryInfo entry
     * @param version: CloudSaveVersion version
     * @param fromOtherDevice: boolean from another device
     */
    async function askRestore(entry: SaveEntryInfo, version: CloudSaveVersion, fromOtherDevice: boolean) {
        const values = { entry: entry.name, date: formatDate(version.modified), device: deviceLabel(version) };
        const shared = entry.binding !== 'GAME' ? `\n\n${bindingText($t, entry)}` : '';
        const confirmed = await askConfirm(
            $t(fromOtherDevice ? 'saves.apply_title' : 'saves.restore_title'),
            $t(fromOtherDevice ? 'saves.apply_confirm' : 'saves.restore_confirm', { values }) + shared,
            $t(fromOtherDevice ? 'saves.apply' : 'saves.restore')
        );
        if (!confirmed) return;
        await run(
            () =>
                fromOtherDevice
                    ? applySaveVersion(gameId, owningGameId, jwt, entry.name, version.saveGameUUID)
                    : restoreSaveVersion(gameId, owningGameId, jwt, entry.name, version.saveGameUUID),
            $t(fromOtherDevice ? 'saves.applied' : 'saves.restored', { values: { entry: entry.name } })
        );
    }

    /**
     * Asks before deleting a version
     * @param version: CloudSaveVersion version
     */
    async function askDeleteVersion(version: CloudSaveVersion) {
        const values = { entry: version.entryName, date: formatDate(version.modified) };
        const confirmed = await askConfirm(
            $t('saves.delete_version_title'),
            $t('saves.delete_version_confirm', { values }),
            $t('common.delete'),
            true
        );
        if (!confirmed) return;
        await run(async () => {
            const res = await fetch(
                `${serverUrl.replace(/\/$/, '')}/api/user/save-game/delete?saveGameUUID=${encodeURIComponent(version.saveGameUUID)}`,
                { method: 'POST', headers: { Authorization: `Bearer ${jwt}` } }
            );
            if (!res.ok) throw new Error(await deleteError(res));
        }, $t('saves.version_deleted', { values }));
    }

    /**
     * Helper Method: Error text of a failed delete, with the status and the answer of the server
     * @param res: Response answer
     * @return Promise<string> text
     */
    async function deleteError(res: Response): Promise<string> {
        const body = (await res.text().catch(() => '')).trim();
        return `${$t('saves.delete_error')} (${res.status}${body ? `: ${body}` : ''})`;
    }

    /**
     * Asks before deleting an archive
     * @param group: CloudSaveVersion[] versions
     */
    async function askDeleteArchive(group: CloudSaveVersion[]) {
        const first = group[0];
        const values = { entry: first.entryName, count: group.length };
        const confirmed = await askConfirm(
            $t('saves.delete_archive_title'),
            $t('saves.delete_archive_confirm', { values }),
            $t('common.delete'),
            true
        );
        if (!confirmed) return;
        await run(async () => {
            const res = await fetch(`${serverUrl.replace(/\/$/, '')}/api/user/save-games/delete-slot`, {
                method: 'POST',
                headers: { Authorization: `Bearer ${jwt}`, 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    binding: first.binding,
                    owningGameUUID: first.owningGameUUID,
                    shareKey: first.shareKey,
                    entryName: first.entryName,
                    deviceId: first.slotDeviceId
                })
            });
            if (!res.ok) throw new Error(await deleteError(res));
        }, $t('saves.archive_deleted', { values }));
    }

    /**
     * Closes on Escape
     * @param e: KeyboardEvent event
     */
    function onKeydown(e: KeyboardEvent) {
        if (e.key === 'Escape' && $dialogQueue.length === 0 && !conflicts) onClose();
    }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="sm-backdrop" onclick={onClose}>
    <div
            class="sm-box"
            onclick={(e) => e.stopPropagation()}
            onkeydown={onKeydown}
            role="dialog"
            tabindex="-1"
            aria-modal="true"
            aria-label={$t('saves.manage_title')}
    >
        <div class="sm-head">
            <div>
                <h2>{$t('saves.manage_title')}</h2>
                <p class="sm-sub">{gameTitle}</p>
            </div>
            <button type="button" class="sm-btn sm-btn-primary" disabled={busy || entries.length === 0} onclick={() => syncNow()}>
                {busy ? $t('saves.syncing') : $t('saves.sync_now')}
            </button>
        </div>

        {#if actionError}<div class="sm-error">{actionError}</div>{/if}

        {#if loading && entries.length === 0}
            <p class="sm-muted">{$t('saves.loading')}</p>
        {:else if loadError && entries.length === 0}
            <div class="sm-error">{loadError}</div>
        {:else if entries.length === 0}
            <p class="sm-muted">{$t('saves.no_entries')}</p>
        {:else}
            {#if loadError}<div class="sm-error">{loadError}</div>{/if}
            {#each entries as entry (entry.name)}
                {@const own = ownVersions(entry)}
                {@const others = otherDeviceVersions(entry)}
                <section class="sm-entry">
                    <div class="sm-entry-head">
                        <span class="sm-name">{entry.name}</span>
                        <span class="sm-tag">{$t(`saves.kind.${entry.kind}`)}</span>
                        <span class="sm-tag">{$t(`saves.source.${entry.source}`)}</span>
                        {#if entry.conflictPending}<span class="sm-tag sm-warn">{$t('saves.status.conflict_pending')}</span>{/if}
                        {#if lastStatus[entry.name]}
                            <span class="sm-tag">{statusText($t, lastStatus[entry.name])}</span>
                        {/if}
                    </div>
                    <div class="sm-binding">{bindingText($t, entry)}</div>
                    {#if entry.error}
                        <div class="sm-error">{entryErrorText($t, entry.error)}</div>
                        <div class="sm-path">{entry.template}</div>
                    {:else}
                        <div class="sm-path-row">
                            <span class="sm-path" title={entry.path ?? ''}>{entry.path}</span>
                            <button type="button" class="sm-btn sm-small" onclick={() => openSaveEntry(gameId, entry.name).catch((e) => (actionError = String(e)))}>
                                {$t('saves.open_folder')}
                            </button>
                        </div>
                    {/if}

                    {#if own.length === 0}
                        <p class="sm-muted sm-small-text">{$t('saves.no_versions')}</p>
                    {:else}
                        <table class="sm-versions">
                            <thead>
                            <tr>
                                <th>{$t('saves.version_date')}</th>
                                <th>{$t('saves.version_device')}</th>
                                <th></th>
                            </tr>
                            </thead>
                            <tbody>
                            {#each own as version, index (version.saveGameUUID)}
                                <tr>
                                    <td>
                                        {formatDate(version.modified)}
                                        {#if index === 0}<span class="sm-tag">{$t('saves.newest')}</span>{/if}
                                        {#if version.checksum && version.checksum === entry.localHash}<span class="sm-tag">{$t('saves.matches_local')}</span>{/if}
                                    </td>
                                    <td>{deviceLabel(version)}</td>
                                    <td class="sm-actions">
                                        {#if index > 0 && !entry.error}
                                            <button type="button" class="sm-btn sm-small" disabled={busy} onclick={() => askRestore(entry, version, false)}>
                                                {$t('saves.restore')}
                                            </button>
                                        {/if}
                                        <button type="button" class="sm-btn sm-small sm-danger" disabled={busy} onclick={() => askDeleteVersion(version)}>
                                            {$t('common.delete')}
                                        </button>
                                    </td>
                                </tr>
                            {/each}
                            </tbody>
                        </table>
                    {/if}

                    {#if others.length > 0}
                        <button type="button" class="sm-btn sm-small sm-toggle" onclick={() => (expandedOthers = { ...expandedOthers, [entry.name]: !expandedOthers[entry.name] })}>
                            {$t('saves.other_devices', { values: { count: others.length } })}
                        </button>
                        {#if expandedOthers[entry.name]}
                            <table class="sm-versions">
                                <tbody>
                                {#each others as version (version.saveGameUUID)}
                                    <tr>
                                        <td>{formatDate(version.modified)}</td>
                                        <td>{deviceLabel(version)}</td>
                                        <td class="sm-actions">
                                            {#if !entry.error}
                                                <button type="button" class="sm-btn sm-small" disabled={busy} onclick={() => askRestore(entry, version, true)}>
                                                    {$t('saves.apply')}
                                                </button>
                                            {/if}
                                        </td>
                                    </tr>
                                {/each}
                                </tbody>
                            </table>
                        {/if}
                    {/if}
                </section>
            {/each}
        {/if}

        {#if unused.length > 0}
            <section class="sm-entry sm-unused">
                <h3>{$t('saves.unused_title')}</h3>
                <p class="sm-muted sm-small-text">{$t('saves.unused_hint')}</p>
                {#each unused as group (group[0].saveGameUUID)}
                    <div class="sm-path-row">
                        <span>
                            <span class="sm-name">{group[0].entryName}</span>
                            <span class="sm-muted sm-small-text">
                                {bindingText($t, { binding: group[0].binding, shareKey: group[0].shareKey, perDevice: !!group[0].slotDeviceId })}
                                · {$t('saves.version_count', { values: { count: group.length } })}
                            </span>
                        </span>
                        <button type="button" class="sm-btn sm-small sm-danger" disabled={busy} onclick={() => askDeleteArchive(group)}>
                            {$t('saves.delete_archive')}
                        </button>
                    </div>
                {/each}
            </section>
        {/if}

        <div class="sm-footer">
            <button type="button" class="sm-btn" onclick={onClose}>{$t('common.close')}</button>
        </div>
    </div>
</div>

{#if conflicts}
    <SaveConflictDialog
            title={gameTitle}
            {conflicts}
            allowSkip={false}
            confirmLabel={$t('saves.apply_decisions')}
            onDecide={(decisions) => {
                conflicts = null;
                syncNow(decisions);
            }}
            onCancel={() => (conflicts = null)}
    />
{/if}

<style>
    .sm-backdrop {
        position: fixed;
        inset: 0;
        z-index: 9999;
        background: rgba(0, 0, 0, 0.65);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
    }

    .sm-box {
        width: 760px;
        max-width: 100%;
        max-height: 90vh;
        overflow-y: auto;
        background: #1b1f27;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 8px;
        box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
        padding: 22px 24px;
        outline: none;
        box-sizing: border-box;
    }

    .sm-head {
        display: flex;
        justify-content: space-between;
        align-items: flex-start;
        gap: 16px;
        margin-bottom: 12px;
    }

    h2 {
        margin: 0;
        color: #ffffff;
        font-size: 1.15rem;
        font-weight: 600;
    }

    h3 {
        margin: 0 0 4px;
        color: #ffffff;
        font-size: 0.95rem;
    }

    .sm-sub,
    .sm-muted {
        margin: 2px 0 0;
        color: #8f98a0;
        font-size: 0.86rem;
    }

    .sm-small-text {
        font-size: 0.78rem;
    }

    .sm-entry {
        margin-top: 12px;
        padding: 12px 14px;
        background: rgba(255, 255, 255, 0.03);
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 6px;
    }

    .sm-entry-head {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 6px;
    }

    .sm-name {
        color: #ffffff;
        font-weight: 600;
        font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
    }

    .sm-tag {
        padding: 1px 6px;
        margin-left: 4px;
        background: rgba(255, 255, 255, 0.07);
        border-radius: 3px;
        color: #acb2b8;
        font-size: 0.72rem;
    }

    .sm-warn {
        background: rgba(232, 168, 56, 0.18);
        color: #e8a838;
    }

    .sm-binding {
        margin-top: 4px;
        color: #8f98a0;
        font-size: 0.8rem;
    }

    .sm-path-row {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: 10px;
        margin-top: 8px;
    }

    .sm-path {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: #c6d4df;
        font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
        font-size: 0.78rem;
    }

    .sm-versions {
        width: 100%;
        margin-top: 10px;
        border-collapse: collapse;
        font-size: 0.82rem;
        color: #dfe3e6;
    }

    .sm-versions th {
        text-align: left;
        color: #8f98a0;
        font-weight: 500;
        padding: 4px 6px;
        border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    }

    .sm-versions td {
        padding: 5px 6px;
        border-bottom: 1px solid rgba(255, 255, 255, 0.04);
    }

    .sm-actions {
        text-align: right;
        white-space: nowrap;
    }

    .sm-error {
        margin-top: 8px;
        color: #ff7b7b;
        font-size: 0.84rem;
    }

    .sm-footer {
        display: flex;
        justify-content: flex-end;
        margin-top: 18px;
    }

    .sm-btn {
        margin: 0 0 0 6px;
        padding: 8px 14px;
        background: rgba(255, 255, 255, 0.08);
        border: none;
        border-radius: 4px;
        color: #dfe3e6;
        font-size: 0.86rem;
        cursor: pointer;
    }

    .sm-btn:hover:not(:disabled) {
        background: rgba(255, 255, 255, 0.14);
    }

    .sm-btn:disabled {
        opacity: 0.45;
        cursor: default;
    }

    .sm-small {
        padding: 4px 10px;
        font-size: 0.78rem;
    }

    .sm-toggle {
        margin: 10px 0 0;
    }

    .sm-btn-primary {
        background: #66c0f4;
        color: #0e141b;
        font-weight: 600;
    }

    .sm-btn-primary:hover:not(:disabled) {
        background: #8dd0f7;
    }

    .sm-danger {
        background: rgba(201, 74, 74, 0.25);
        color: #ffb3b3;
    }

    .sm-danger:hover:not(:disabled) {
        background: rgba(201, 74, 74, 0.45);
    }
</style>
