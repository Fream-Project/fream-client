<script lang="ts">
    import { t } from 'svelte-i18n';
    import { onMount } from 'svelte';
    import { askConfirm, showAlert } from '#lib/dialogs.ts';
    import { ensureLocalDevice, getLocalDeviceId } from '#lib/api/devices.ts';
    import { getActiveServer } from '#lib/api.ts';
    import { bindingText } from '#lib/saveTexts.ts';
    import type { CloudSaveVersion } from '#lib/types.ts';

    /**
     * Cloud archives shared by all games of an executor, binding GLOBAL, e.g. emulator settings: versions,
     * restore, each game loads it at its next start, delete
     */

    let versions = $state<CloudSaveVersion[]>([]);
    let loading = $state(true);
    let error = $state('');
    let busy = $state(false);
    let myDeviceId = $state('');

    /**
     * Save API URL
     * @return string URL
     */
    function base(): string {
        return getActiveServer().replace(/\/$/, '');
    }

    /**
     * JWT header
     * @return Record<string, string> Header map
     */
    function headers(): Record<string, string> {
        return { Authorization: `Bearer ${localStorage.getItem('authToken') || ''}` };
    }

    onMount(() => {
        void ensureLocalDevice().then(() => (myDeviceId = getLocalDeviceId())).catch(() => {});
        void load();
    });

    /**
     * Loads all save versions
     */
    async function load() {
        loading = true;
        error = '';
        try {
            const res = await fetch(`${base()}/api/user/save-games`, { headers: headers() });
            if (!res.ok) throw new Error(String(res.status));
            const all: CloudSaveVersion[] = await res.json();
            versions = all.filter((v) => v.binding === 'GLOBAL');
        } catch {
            error = $t('saves.versions_load_error');
        } finally {
            loading = false;
        }
    }

    const archives = $derived.by(() => {
        const groups = new Map<string, CloudSaveVersion[]>();
        for (const v of versions) {
            const key = `${v.shareKey ?? ''}|${v.entryName}|${v.slotDeviceId ?? ''}`;
            groups.set(key, [...(groups.get(key) ?? []), v]);
        }
        return [...groups.values()].map((g) => g.sort((a, b) => b.modified.localeCompare(a.modified)));
    });

    /**
     * Device name of a version
     * @param id: string | null device id
     * @param name: string | null device name
     * @return string Name
     */
    function deviceLabel(id: string | null, name: string | null): string {
        if (id && id === myDeviceId) return $t('saves.this_device');
        return name || $t('saves.unknown_device');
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
     * Runs an action, reloads and shows the result in a notice
     * @param action: () => Promise<void> action
     * @param done: string text on success
     */
    async function act(action: () => Promise<void>, done: string) {
        if (busy) return;
        busy = true;
        let failure: string | null = null;
        try {
            await action();
        } catch (e) {
            failure = e instanceof Error ? e.message : String(e);
        } finally {
            busy = false;
        }
        await load();
        if (failure) void showAlert($t('common.error'), failure, $t('common.close'));
        else void showAlert($t('saves.done_title'), done, $t('common.close'));
    }

    /**
     * Helper Method: Error text of a failed request, with the status and the answer of the server
     * @param res: Response answer
     * @param text: string what failed
     * @return Promise<string> text
     */
    async function requestError(res: Response, text: string): Promise<string> {
        const body = (await res.text().catch(() => '')).trim();
        return `${text} (${res.status}${body ? `: ${body}` : ''})`;
    }

    /**
     * Asks before restoring
     * @param version: CloudSaveVersion version
     */
    async function askRestore(version: CloudSaveVersion) {
        if (!(await askConfirm($t('saves.restore_title'), $t('saves.global_hint'), $t('saves.restore')))) return;
        await act(async () => {
            const res = await fetch(
                `${base()}/api/user/save-game/${encodeURIComponent(version.saveGameUUID)}/restore?deviceId=${encodeURIComponent(myDeviceId)}`,
                { method: 'POST', headers: headers() }
            );
            if (!res.ok) throw new Error(await requestError(res, $t('saves.restore_error')));
        }, $t('saves.global_restored'));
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
        await act(async () => {
            const res = await fetch(`${base()}/api/user/save-games/delete-slot`, {
                method: 'POST',
                headers: { ...headers(), 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    binding: 'GLOBAL',
                    owningGameUUID: null,
                    shareKey: first.shareKey,
                    entryName: first.entryName,
                    deviceId: first.slotDeviceId
                })
            });
            if (!res.ok) throw new Error(await requestError(res, $t('saves.delete_error')));
        }, $t('saves.archive_deleted', { values }));
    }
</script>

<div class="gs-root">
    <h2>{$t('saves.global_title')}</h2>
    <p class="setting-hint">{$t('saves.global_hint')}</p>
    {#if loading && versions.length === 0}
        <p class="setting-hint">{$t('saves.loading')}</p>
    {:else if error}
        <p class="gs-error">{error}</p>
    {:else if archives.length === 0}
        <p class="setting-hint">{$t('saves.global_empty')}</p>
    {:else}
        {#each archives as group (group[0].saveGameUUID)}
            <div class="gs-archive">
                <div class="gs-head">
                    <span>
                        <span class="gs-name">{group[0].shareKey} / {group[0].entryName}</span>
                        {#if group[0].slotDeviceId}
                            <span class="gs-meta">{deviceLabel(group[0].slotDeviceId, group.find((v) => v.deviceId === group[0].slotDeviceId)?.deviceName ?? null)}</span>
                        {/if}
                        <span class="gs-meta">{bindingText($t, { binding: 'GLOBAL', shareKey: group[0].shareKey, perDevice: !!group[0].slotDeviceId })}</span>
                    </span>
                    <button class="btn-action" disabled={busy} onclick={() => askDeleteArchive(group)}>{$t('saves.delete_archive')}</button>
                </div>
                <table class="gs-versions">
                    <tbody>
                    {#each group as version, index (version.saveGameUUID)}
                        <tr>
                            <td>{formatDate(version.modified)}{#if index === 0} <span class="gs-tag">{$t('saves.newest')}</span>{/if}</td>
                            <td>{deviceLabel(version.deviceId, version.deviceName)}</td>
                            <td class="gs-actions">
                                {#if index > 0}
                                    <button class="btn-action" disabled={busy} onclick={() => askRestore(version)}>{$t('saves.restore')}</button>
                                {/if}
                            </td>
                        </tr>
                    {/each}
                    </tbody>
                </table>
            </div>
        {/each}
    {/if}
</div>

<style>
    .gs-root h2 {
        margin: 0 0 6px;
    }

    .gs-archive {
        margin-top: 12px;
        padding: 12px 14px;
        background: rgba(255, 255, 255, 0.03);
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 6px;
    }

    .gs-head {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: 12px;
    }

    .gs-name {
        color: #ffffff;
        font-weight: 600;
        font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
    }

    .gs-meta {
        margin-left: 8px;
        color: #8f98a0;
        font-size: 0.78rem;
    }

    .gs-tag {
        padding: 1px 6px;
        background: rgba(255, 255, 255, 0.07);
        border-radius: 3px;
        color: #acb2b8;
        font-size: 0.72rem;
    }

    .gs-versions {
        width: 100%;
        margin-top: 8px;
        border-collapse: collapse;
        color: #dfe3e6;
        font-size: 0.82rem;
    }

    .gs-versions td {
        padding: 5px 6px;
        border-bottom: 1px solid rgba(255, 255, 255, 0.04);
    }

    .gs-actions {
        text-align: right;
    }

    .gs-error {
        color: #ff7b7b;
        font-size: 0.85rem;
    }
</style>
