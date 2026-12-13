<script lang="ts">
    import { t } from 'svelte-i18n';
    import { onMount } from 'svelte';
    import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
    import {
        ensureLocalDevice,
        setLocalDeviceName,
        fetchKnownDevices,
        deleteKnownDevice,
        localDeviceId,
        localDeviceName,
        localDeviceNameCustom,
        type KnownDevice
    } from '#lib/api/devices.ts';

    /**
     * This device's name, and the user's stored devices, remove one, optionally with its per-device saves
     */

    let nameInput = $state('');
    let nameMessage = $state('');
    let devices = $state<KnownDevice[]>([]);
    let loadError = $state('');
    let message = $state('');
    let removing = $state<KnownDevice | null>(null);

    onMount(() => {
        void ensureLocalDevice().then((identity) => {
            nameInput = identity.customName ? identity.name : '';
        });
        void loadDevices();
    });

    /**
     * Loads the known devices
     */
    async function loadDevices() {
        loadError = '';
        try {
            devices = await fetchKnownDevices();
        } catch {
            loadError = $t('settings.devices.load_error');
        }
    }

    /**
     * Saves the device name
     */
    async function saveName() {
        nameMessage = '';
        try {
            await setLocalDeviceName(nameInput);
            nameMessage = $t('settings.devices.name_saved');
            await loadDevices();
        } catch (e) {
            nameMessage = String(e);
        }
    }

    /**
     * Removes a device
     * @param device: KnownDevice device
     * @param deleteSaves: boolean also delete its saves
     */
    async function remove(device: KnownDevice, deleteSaves: boolean) {
        removing = null;
        message = '';
        try {
            const count = await deleteKnownDevice(device.deviceId, deleteSaves);
            message = $t('settings.devices.removed', { values: { name: device.name, count } });
        } catch (e) {
            message = String(e);
        }
        await loadDevices();
    }

    /**
     * Date as text
     * @param value: string | null ISO date
     * @return string Text, empty for null
     */
    function formatDate(value: string | null): string {
        if (!value) return $t('common.unknown');
        const date = new Date(value);
        return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
    }
</script>

<div class="settings-list">
    <div class="setting-row">
        <div class="setting-label">
            <span>{$t('settings.devices.name_label')}:</span>
        </div>
        <div class="path-control-group">
            <input
                    type="text"
                    class="form-input path-input"
                    bind:value={nameInput}
                    placeholder={$localDeviceNameCustom ? '' : $localDeviceName}
                    maxlength="64"
            />
            <button class="btn-action btn-browse" onclick={saveName}>{$t('common.save')}</button>
        </div>
    </div>
    <p class="setting-hint">{$t('settings.devices.name_hint')}{nameMessage ? ` ${nameMessage}` : ''}</p>

    <h3 class="dv-heading">{$t('settings.devices.known')}</h3>
    <p class="setting-hint">{$t('settings.devices.known_hint')}</p>
    {#if loadError}
        <p class="dv-error">{loadError}</p>
    {/if}
    {#if message}
        <p class="setting-hint">{message}</p>
    {/if}
    {#each devices as device (device.deviceId)}
        <div class="setting-row dv-row">
            <div class="dv-info">
                <span class="dv-name">{device.name}</span>
                {#if device.deviceId === $localDeviceId}
                    <span class="dv-tag">{$t('settings.devices.this_device')}</span>
                {:else if device.online}
                    <span class="dv-tag">{$t('settings.devices.online')}</span>
                {/if}
                <span class="dv-meta">{$t('settings.devices.last_seen', { values: { date: formatDate(device.lastSeen) } })}</span>
            </div>
            <button class="btn-action" onclick={() => (removing = device)}>{$t('settings.devices.remove')}</button>
        </div>
    {/each}
</div>

{#if removing}
    {@const device = removing}
    <ConfirmDialog
            title={$t('settings.devices.remove_title')}
            message={$t('settings.devices.remove_desc', { values: { name: device.name } })}
            confirmLabel={$t('settings.devices.remove')}
            danger={true}
            checkboxLabel={$t('settings.devices.remove_with_saves')}
            onConfirm={(withSaves) => remove(device, withSaves)}
            onCancel={() => (removing = null)}
    />
{/if}

<style>
    .dv-heading {
        margin: 18px 0 4px;
        color: #ffffff;
        font-size: 0.95rem;
    }

    .dv-row {
        justify-content: space-between;
        align-items: center;
    }

    .dv-info {
        display: flex;
        flex-wrap: wrap;
        align-items: baseline;
        gap: 8px;
    }

    .dv-name {
        color: #ffffff;
        font-weight: 600;
    }

    .dv-tag {
        padding: 1px 6px;
        background: rgba(102, 192, 244, 0.15);
        border-radius: 3px;
        color: #66c0f4;
        font-size: 0.72rem;
    }

    .dv-meta {
        color: #8f98a0;
        font-size: 0.78rem;
    }

    .dv-error {
        color: #ff7b7b;
        font-size: 0.85rem;
    }
</style>
