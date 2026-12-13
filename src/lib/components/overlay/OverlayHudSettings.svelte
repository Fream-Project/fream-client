<script lang="ts">
    import { onMount } from 'svelte';
    import { t } from 'svelte-i18n';
    import { invoke } from '@tauri-apps/api/core';
    import { hudSettings, HUD_GROUPS, defaultHudSettings, itemAvailable, type HudItem, type HudSettings, type PerfSnapshot } from '#lib/overlayHud.ts';

    /**
     * One sample: which values this system provides at all
     */
    let probe = $state<PerfSnapshot | null>(null);
    onMount(async () => {
        try {
            probe = (await invoke('overlay_perf_snapshot')) as PerfSnapshot;
        } catch {
            probe = null;
        }
    });

    /**
     * Changes a setting
     * @param key: K setting
     * @param value: HudSettings[K] value
     */
    function set<K extends keyof HudSettings>(key: K, value: HudSettings[K]) {
        hudSettings.update((s) => ({ ...s, [key]: value }));
    }

    /**
     * Shows or hides a value
     * @param item: HudItem value
     */
    function toggleItem(item: HudItem) {
        hudSettings.update((s) => ({ ...s, items: { ...s.items, [item]: !s.items[item] } }));
    }

    /**
     * Shows or hides a group
     * @param items: HudItem[] values
     * @param value: boolean shown
     */
    function setGroup(items: HudItem[], value: boolean) {
        hudSettings.update((s) => ({ ...s, items: { ...s.items, ...Object.fromEntries(items.map((i) => [i, value])) } }));
    }

    /**
     * Resets the HUD
     */
    function reset() {
        hudSettings.set({ ...defaultHudSettings(), enabled: $hudSettings.enabled });
    }

    const POSITIONS = ['top-left', 'top-right', 'bottom-left', 'bottom-right'] as const;
    const SIZES = ['small', 'medium', 'large'] as const;
    const INTERVALS = [250, 500, 1000, 2000];
</script>

{#snippet choices(key: 'coreStyle' | 'position' | 'layout' | 'size', options: string[][])}
    <span class="hs-choices">
        {#each options as [value, label] (value)}
            <button type="button" class:active={$hudSettings[key] === value} aria-pressed={$hudSettings[key] === value} onclick={() => set(key, value as never)}>
                {$t(label)}
            </button>
        {/each}
    </span>
{/snippet}

<div class="hs">
    <label class="hs-master">
        <span>
            <strong>{$t('overlay.hud.enabled')}</strong>
            <small>{$t('overlay.hud.enabled_hint')}</small>
        </span>
        <input type="checkbox" class="hs-switch" checked={$hudSettings.enabled} onchange={() => set('enabled', !$hudSettings.enabled)} />
    </label>

    {#each HUD_GROUPS as group (group.key)}
        <section class="hs-group">
            <header>
                <h3>{$t(`overlay.hud.group.${group.key}`)}</h3>
                <span class="hs-group-btns">
                    <button type="button" onclick={() => setGroup(group.items, true)}>{$t('overlay.hud.all')}</button>
                    <button type="button" onclick={() => setGroup(group.items, false)}>{$t('overlay.hud.none')}</button>
                </span>
            </header>
            {#each group.items as item (item)}
                <label class="hs-row">
                    <input type="checkbox" checked={$hudSettings.items[item]} onchange={() => toggleItem(item)} />
                    <span>
                        {$t(`overlay.hud.item.${item}`)}
                        <small>{$t(`overlay.hud.item_hint.${item}`)}</small>
                        {#if !itemAvailable(item, probe)}<small class="hs-na">{$t('overlay.hud.unavailable')}</small>{/if}
                    </span>
                </label>
                {#if item === 'cpuCores' && $hudSettings.items.cpuCores}
                    <div class="hs-sub">
                        <span>{$t('overlay.hud.core_style')}</span>
                        {@render choices('coreStyle', [['bars', 'overlay.hud.core_style_bars'], ['numbers', 'overlay.hud.core_style_numbers']])}
                    </div>
                {/if}
            {/each}
        </section>
    {/each}

    <section class="hs-group">
        <header><h3>{$t('overlay.hud.group.look')}</h3></header>
        <div class="hs-field">
            <span>{$t('overlay.hud.position')}</span>
            {@render choices('position', POSITIONS.map((p) => [p, `overlay.hud.position_${p.replace('-', '_')}`]))}
        </div>
        <div class="hs-field">
            <span>{$t('overlay.hud.layout')}</span>
            {@render choices('layout', [['row', 'overlay.hud.layout_row'], ['column', 'overlay.hud.layout_column']])}
        </div>
        <div class="hs-field">
            <span>{$t('overlay.hud.size')}</span>
            {@render choices('size', SIZES.map((sz) => [sz, `overlay.hud.size_${sz}`]))}
        </div>
        <div class="hs-field">
            <span>{$t('overlay.hud.interval')}</span>
            <span class="hs-choices">
                {#each INTERVALS as ms (ms)}
                    <button type="button" class:active={$hudSettings.interval === ms} aria-pressed={$hudSettings.interval === ms} onclick={() => set('interval', ms)}>
                        {$t('overlay.hud.interval_value', { values: { seconds: (ms / 1000).toLocaleString() } })}
                    </button>
                {/each}
            </span>
        </div>
        <div class="hs-field">
            <span>{$t('overlay.hud.background')} <small>{$hudSettings.background} {$t('overlay.hud.unit.percent')}</small></span>
            <input type="range" min="0" max="100" step="5" value={$hudSettings.background} oninput={(e) => set('background', Number((e.currentTarget as HTMLInputElement).value))} />
        </div>
        <label class="hs-row">
            <input type="checkbox" checked={$hudSettings.colored} onchange={() => set('colored', !$hudSettings.colored)} />
            <span>{$t('overlay.hud.colored')}</span>
        </label>
        <div class="hs-actions">
            <button type="button" onclick={reset}>{$t('overlay.hud.reset')}</button>
        </div>
        <p class="hs-note">{$t('overlay.hud.note')}</p>
    </section>
</div>

<style>
    .hs {
        height: 100%;
        overflow-y: auto;
        padding: 14px 16px 20px;
        box-sizing: border-box;
        color: #c6d4df;
        font-size: 0.85rem;
        background: #171a21;
    }
    .hs-master {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 12px 14px;
        border-radius: 6px;
        background: #1f2632;
        border: 1px solid rgba(102, 192, 244, 0.25);
        cursor: pointer;
    }
    .hs-master strong { display: block; color: #fff; font-size: 0.95rem; }
    small { display: block; color: #8f98a0; font-size: 0.75rem; margin-top: 2px; }
    .hs-group {
        margin-top: 16px;
        padding-top: 4px;
    }
    .hs-group header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        border-bottom: 1px solid rgba(255, 255, 255, 0.06);
        margin-bottom: 6px;
        padding-bottom: 4px;
    }
    h3 {
        margin: 0;
        font-size: 0.78rem;
        letter-spacing: 0.06em;
        text-transform: uppercase;
        color: #66c0f4;
    }
    .hs-group-btns { display: flex; gap: 6px; }
    button {
        background: #2a3341;
        border: 1px solid rgba(255, 255, 255, 0.08);
        color: #c6d4df;
        border-radius: 4px;
        padding: 3px 10px;
        font-size: 0.75rem;
        cursor: pointer;
    }
    button:hover { background: #34404f; color: #fff; }
    .hs-row {
        display: flex;
        align-items: flex-start;
        gap: 10px;
        padding: 6px 4px;
        border-radius: 4px;
        cursor: pointer;
    }
    .hs-row:hover { background: rgba(255, 255, 255, 0.03); }
    .hs-row input { margin-top: 3px; accent-color: #66c0f4; }
    .hs-sub, .hs-field {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 6px 4px;
    }
    .hs-sub { padding-left: 32px; }
    input[type='range'] {
        min-width: 180px;
        accent-color: #66c0f4;
    }
    .hs-choices {
        display: inline-flex;
        flex-wrap: wrap;
        justify-content: flex-end;
        gap: 4px;
    }
    .hs-choices button.active {
        background: #66c0f4;
        border-color: #66c0f4;
        color: #0b1118;
        font-weight: 600;
    }
    .hs-switch { width: 18px; height: 18px; accent-color: #66c0f4; }
    .hs-actions { display: flex; justify-content: flex-end; margin-top: 10px; }
    .hs-na { color: #d97706; }
    .hs-note { color: #8f98a0; font-size: 0.75rem; margin: 12px 4px 0; line-height: 1.4; }
</style>
