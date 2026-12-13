<script lang="ts">
    import { onDestroy } from 'svelte';
    import { t, locale } from 'svelte-i18n';
    import { invoke } from '@tauri-apps/api/core';
    import { hudSettings, fixed, itemAvailable, type HudItem, type PerfSnapshot } from '#lib/overlayHud.ts';

    /**
     * Statistics line of the in-game overlay, in a corner of the game picture, also while the overlay is closed, it
     * never takes input, every number has a fixed width: nothing moves when a value gets one digit longer
     */
    let { overlayOpen = false }: { overlayOpen?: boolean } = $props();

    let snap = $state<PerfSnapshot | null>(null);
    let now = $state(new Date());

    const s = $derived($hudSettings);
    /**
     * Switched on and provided by this system, see `itemAvailable`.
     * @param item: HudItem
     */
    const on = (item: HudItem) => s.items[item] && itemAvailable(item, snap);
    /**
     * Anything that needs the system values, only the time does not
     */
    const needsSamples = $derived(s.enabled && Object.entries(s.items).some(([k, v]) => v && k !== 'time'));
    const anyItem = $derived(Object.values(s.items).some(Boolean));

    let timer: ReturnType<typeof setInterval> | undefined;
    $effect(() => {
        const interval = s.interval;
        const active = s.enabled && anyItem;
        clearInterval(timer);
        if (!active) return;
        const tickOnce = async () => {
            now = new Date();
            if (!needsSamples) return;
            try {
                snap = (await invoke('overlay_perf_snapshot')) as PerfSnapshot;
            } catch {
                snap = null;
            }
        };
        void tickOnce();
        timer = setInterval(tickOnce, interval);
        return () => clearInterval(timer);
    });
    onDestroy(() => clearInterval(timer));

    /**
     * MB as GB text
     * @param mb: number | null | undefined megabytes
     * @return Text
     */
    const gb = (mb: number | null | undefined) => (mb === null || mb === undefined ? null : mb / 1024);
    const timeText = $derived(now.toLocaleTimeString($locale || 'de', { hour: '2-digit', minute: '2-digit' }));
    const fontSize = $derived(s.size === 'small' ? 11 : s.size === 'large' ? 16 : 13);
</script>

{#if s.enabled && anyItem}
    <div
            class="hud {s.position}"
            class:column={s.layout === 'column'}
            class:colored={s.colored}
            class:below-header={overlayOpen && s.position.startsWith('top')}
            class:under-windows={overlayOpen}
            style="font-size: {fontSize}px; background: rgba(15, 23, 42, {s.background / 100});"
            aria-hidden="true"
    >
        {#if on('fps') || on('frametime') || on('frametimeMax') || on('fpsLow')}
            <span class="grp">
                <b class="lbl fps">{$t('overlay.hud.label.fps')}</b>
                {#if on('fps')}<span class="v">{fixed(snap?.fps, 3)}</span>{/if}
                {#if on('frametime')}<span class="v">{fixed(snap?.frametimeMs, 5, 1)}</span><i>{$t('overlay.hud.unit.ms')}</i>{/if}
                {#if on('frametimeMax')}<i>{$t('overlay.hud.max')}</i><span class="v">{fixed(snap?.frametimeMaxMs, 5, 1)}</span><i>{$t('overlay.hud.unit.ms')}</i>{/if}
                {#if on('fpsLow')}<i>{$t('overlay.hud.low1')}</i><span class="v">{fixed(snap?.fpsLow1, 3)}</span>{/if}
            </span>
        {/if}
        {#if on('cpu') || on('cpuTemp') || on('cpuClock') || on('cpuPower') || on('cpuCores')}
            <span class="grp">
                <b class="lbl cpu">{$t('overlay.hud.label.cpu')}</b>
                {#if on('cpu')}<span class="v">{fixed(snap?.cpuUsage, 3)}</span><i>{$t('overlay.hud.unit.percent')}</i>{/if}
                {#if on('cpuTemp')}<span class="v">{fixed(snap?.cpuTemp, 3)}</span><i>{$t('overlay.hud.unit.celsius')}</i>{/if}
                {#if on('cpuClock')}<span class="v">{fixed(snap?.cpuMhz, 4)}</span><i>{$t('overlay.hud.unit.mhz')}</i>{/if}
                {#if on('cpuPower')}<span class="v">{fixed(snap?.cpuPowerW, 3)}</span><i>{$t('overlay.hud.unit.watt')}</i>{/if}
                {#if on('cpuCores')}
                    {#if s.coreStyle === 'bars'}
                        <span class="cores">
                            {#each snap?.cpuCores ?? [] as u, i (i)}
                                <span class="core"><span class="fill" style="height: {Math.max(4, u)}%;"></span></span>
                            {/each}
                        </span>
                    {:else}
                        <span class="v">{(snap?.cpuCores ?? []).map((u) => fixed(u, 3)).join(' ')}</span>
                    {/if}
                {/if}
            </span>
        {/if}
        {#if on('gpu') || on('gpuTemp') || on('gpuHotspot') || on('gpuMemTemp') || on('gpuClock') || on('gpuMemClock') || on('gpuPower') || on('gpuFan') || on('vram')}
            <span class="grp">
                <b class="lbl gpu">{$t('overlay.hud.label.gpu')}</b>
                {#if on('gpu')}<span class="v">{fixed(snap?.gpuUsage, 3)}</span><i>{$t('overlay.hud.unit.percent')}</i>{/if}
                {#if on('gpuTemp')}<span class="v">{fixed(snap?.gpuTemp, 3)}</span><i>{$t('overlay.hud.unit.celsius')}</i>{/if}
                {#if on('gpuHotspot')}<i>{$t('overlay.hud.hotspot')}</i><span class="v">{fixed(snap?.gpuHotspot, 3)}</span><i>{$t('overlay.hud.unit.celsius')}</i>{/if}
                {#if on('gpuMemTemp')}<i>{$t('overlay.hud.mem')}</i><span class="v">{fixed(snap?.gpuMemTemp, 3)}</span><i>{$t('overlay.hud.unit.celsius')}</i>{/if}
                {#if on('gpuClock')}<span class="v">{fixed(snap?.gpuMhz, 4)}</span><i>{$t('overlay.hud.unit.mhz')}</i>{/if}
                {#if on('gpuMemClock')}<i>{$t('overlay.hud.mem')}</i><span class="v">{fixed(snap?.gpuMemMhz, 4)}</span><i>{$t('overlay.hud.unit.mhz')}</i>{/if}
                {#if on('gpuPower')}<span class="v">{fixed(snap?.gpuPowerW, 3)}</span><i>{$t('overlay.hud.unit.watt')}</i>{/if}
                {#if on('gpuFan')}<span class="v">{fixed(snap?.gpuFanRpm, 4)}</span><i>{$t('overlay.hud.unit.rpm')}</i>{/if}
                {#if on('vram')}<b class="lbl sub">{$t('overlay.hud.label.vram')}</b><span class="v">{fixed(gb(snap?.vramUsedMb), 4, 1)}</span><i>/</i><span class="v">{fixed(gb(snap?.vramTotalMb), 4, 1)}</span><i>{$t('overlay.hud.unit.gb')}</i>{/if}
            </span>
        {/if}
        {#if on('ram') || on('swap')}
            <span class="grp">
                {#if on('ram')}<b class="lbl ram">{$t('overlay.hud.label.ram')}</b><span class="v">{fixed(gb(snap?.ramUsedMb), 4, 1)}</span><i>/</i><span class="v">{fixed(gb(snap?.ramTotalMb), 4, 1)}</span><i>{$t('overlay.hud.unit.gb')}</i>{/if}
                {#if on('swap')}<b class="lbl ram">{$t('overlay.hud.label.swap')}</b><span class="v">{fixed(gb(snap?.swapUsedMb), 4, 1)}</span><i>{$t('overlay.hud.unit.gb')}</i>{/if}
            </span>
        {/if}
        {#if on('battery') || on('time')}
            <span class="grp">
                {#if on('battery')}<b class="lbl bat">{$t('overlay.hud.label.battery')}</b><span class="v">{fixed(snap?.batteryPercent, 3)}</span><i>{$t('overlay.hud.unit.percent')}</i><span class="v">{fixed(snap?.batteryWatts, 5, 1)}</span><i>{$t('overlay.hud.unit.watt')}</i>{/if}
                {#if on('time')}<span class="v">{timeText}</span>{/if}
            </span>
        {/if}
    </div>
{/if}

<style>
    .hud {
        position: fixed;
        z-index: 100000;
        display: flex;
        flex-wrap: nowrap;
        align-items: center;
        gap: 0.9em;
        padding: 0.3em 0.7em;
        border-radius: 8px;
        border: 1px solid rgba(148, 163, 184, 0.15);
        font-family: monospace;
        color: rgba(226, 232, 240, 0.92);
        white-space: pre;
        pointer-events: none;
        line-height: 1.35;
        text-shadow: 0 1px 2px rgba(0, 0, 0, 0.6);
    }
    .hud.column {
        flex-direction: column;
        align-items: flex-start;
        gap: 0.1em;
    }
    .top-left { top: 8px; left: 8px; }
    .top-right { top: 8px; right: 8px; }
    .bottom-left { bottom: 8px; left: 8px; }
    .bottom-right { bottom: 8px; right: 8px; }
    /* Overlay open: behind its windows (it must not cover their buttons); closed: on top of everything. */
    .hud.under-windows { z-index: 5; }
    /* Overlay open: below its header (game title / clock). */
    .top-left.below-header,
    .top-right.below-header { top: 72px; }

    .grp {
        display: inline-flex;
        align-items: center;
        gap: 0.35em;
    }
    .lbl {
        font-weight: 700;
        margin-right: 0.15em;
    }
    .lbl.sub { margin-left: 0.4em; }
    .colored .lbl.fps { color: #f1f5f9; }
    .colored .lbl.cpu { color: #66c0f4; }
    .colored .lbl.gpu { color: #a4d007; }
    .colored .lbl.ram { color: #e879f9; }
    .colored .lbl.bat { color: #fbbf24; }
    .v { font-variant-numeric: tabular-nums; }
    i {
        font-style: normal;
        opacity: 0.7;
    }
    /* A unit sticks to its number ("14%", "71°C"); the group's gap separates the values. */
    .v + i {
        margin-left: -0.3em;
    }

    .cores {
        display: inline-flex;
        align-items: flex-end;
        gap: 1px;
        height: 1em;
        margin-left: 0.2em;
    }
    .core {
        position: relative;
        width: 0.35em;
        height: 100%;
        background: rgba(148, 163, 184, 0.22);
        border-radius: 1px;
        overflow: hidden;
    }
    .core .fill {
        position: absolute;
        left: 0;
        right: 0;
        bottom: 0;
        background: #66c0f4;
    }
</style>
