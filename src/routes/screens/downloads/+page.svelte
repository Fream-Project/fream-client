<script lang="ts">
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import '#lib/styles/downloads.css';

    import { onMount, onDestroy } from 'svelte';
    import { t } from 'svelte-i18n';
    import {
        downloadStore,
        downloadThreads,
        downloadSpeedLimitMB,
        clampThreads,
        clampSpeedLimit,
        takeSpeedSample,
        MIN_THREADS,
        MAX_THREADS,
        type DownloadItem
    } from '#lib/stores/downloadStore.ts';
    import { getBannerUrl } from '#lib/api.ts';
    import { formatGB, formatSpeed } from '#lib/utils/format.ts';

    const SAMPLE_COUNT = 40;
    const SAMPLE_INTERVAL_MS = 1000;
    const MIN_SCALE = 1024 * 1024;

    let graphInterval: ReturnType<typeof setInterval>;

    let networkHistory: number[] = new Array(SAMPLE_COUNT).fill(0);
    let diskHistory: number[] = new Array(SAMPLE_COUNT).fill(0);
    let timeHistory: string[] = new Array(SAMPLE_COUNT).fill('');
    let peakSpeedBytes = 0;

    let hoveredIndex: number | null = null;
    let hoverX = 0;
    let hoverY = 0;

    let showSettings = false;
    let settingsRef: HTMLElement;
    let pendingIds = new Set<string>();

    let threadInput: number = $downloadThreads;
    let speedInput: number = $downloadSpeedLimitMB;

    $: activeItem = $downloadStore.find(i => i.status === 'active') ?? null;
    $: haltedItems = $downloadStore.filter(i => i.status === 'paused' || i.status === 'error');
    $: current = activeItem ?? haltedItems[0] ?? null;

    $: pendingItems = $downloadStore.filter(
        i =>
            (i.status === 'queued' || i.status === 'paused' || i.status === 'error') &&
            i.id !== current?.id
    );
    $: completedItems = $downloadStore.filter(i => i.status === 'completed');

    $: graphScale = Math.max(MIN_SCALE, ...networkHistory, ...diskHistory) * 1.1;
    $: networkBars = networkHistory.map(value => (value / graphScale) * 100);
    $: diskLinePoints = diskHistory
        .map((value, i) => `${((i + 0.5) / SAMPLE_COUNT) * 100},${100 - (value / graphScale) * 100}`)
        .join(' ');

    $: currentLabel = current ? statusLabel(current, $t) : '';

    /**
     * Status text of a download
     * @param item: DownloadItem download
     * @param translate: typeof $t translate function
     * @return string Text
     */
    function statusLabel(item: DownloadItem, translate: typeof $t): string {
        if (item.status === 'paused') return item.error ? translate('downloads.paused_error') : translate('downloads.paused');
        if (item.status === 'error') return item.error || translate('downloads.failed');
        if (item.importSource && item.phase === 'downloading') return translate('downloads.phase_importing');
        return translate(`downloads.phase_${item.phase}`);
    }

    /**
     * Downloaded bytes of the download size, the extraction follows behind, see `progress`.
     * @param item: DownloadItem
     * @return number
     */
    function downloadPercent(item: DownloadItem): number {
        if (!(item.totalMB > 0)) return item.progress;
        return Math.min(100, Math.max(0, (item.downloadedMB / item.totalMB) * 100));
    }

    /**
     * Size text
     * @param item: DownloadItem download
     * @return string Text
     */
    function sizeText(item: DownloadItem): string {
        return `${formatGB(Math.min(item.downloadedMB, item.totalMB || item.downloadedMB))} / ${formatGB(item.totalMB)}`;
    }

    /**
     * Percent text
     * @param value: number percent
     * @return string Text
     */
    function formatPercent(value: number): string {
        return `${Math.floor(Math.min(100, Math.max(0, value)))} %`;
    }

    /**
     * Clears the speed graph
     */
    function resetGraph() {
        networkHistory = new Array(SAMPLE_COUNT).fill(0);
        diskHistory = new Array(SAMPLE_COUNT).fill(0);
        timeHistory = new Array(SAMPLE_COUNT).fill('');
        peakSpeedBytes = 0;
    }

    /**
     * Runs an action, button disabled meanwhile
     * @param id: string download id
     * @param action: () => Promise<void> action
     */
    async function withPending(id: string, action: () => Promise<void>) {
        if (pendingIds.has(id)) return;
        pendingIds = new Set(pendingIds).add(id);
        try {
            await action();
        } finally {
            const next = new Set(pendingIds);
            next.delete(id);
            pendingIds = next;
        }
    }

    /**
     * Pauses or resumes
     * @param item: DownloadItem download
     */
    function togglePause(item: DownloadItem) {
        return withPending(item.id, () =>
            item.status === 'active' ? downloadStore.pause(item.id) : downloadStore.resume(item.id)
        );
    }

    /**
     * Cancels a download
     * @param id: string download id
     */
    async function cancel(id: string) {
        await withPending(id, () => downloadStore.cancel(id));
        if (!$downloadStore.some(i => i.status === 'active')) resetGraph();
    }

    /**
     * Opens or closes the settings
     */
    function toggleSettings() {
        showSettings = !showSettings;
        if (showSettings) {
            threadInput = $downloadThreads;
            speedInput = $downloadSpeedLimitMB;
        }
    }

    /**
     * Applies the threads
     */
    function commitThreads() {
        const value = clampThreads(Number(threadInput));
        threadInput = value;
        downloadThreads.set(value);
    }

    /**
     * Applies the speed limit
     */
    function commitSpeedLimit() {
        const value = clampSpeedLimit(Number(speedInput));
        speedInput = value;
        downloadSpeedLimitMB.set(value);
    }

    /**
     * Applies on Enter
     * @param event: KeyboardEvent event
     */
    function handleSettingKey(event: KeyboardEvent) {
        if (event.key === 'Enter') (event.currentTarget as HTMLInputElement).blur();
    }

    /**
     * Closes the settings on outside click
     * @param event: MouseEvent event
     */
    function handleWindowClick(event: MouseEvent) {
        if (showSettings && settingsRef && !settingsRef.contains(event.target as Node)) {
            showSettings = false;
        }
    }

    /**
     * Shows the graph value under the mouse
     * @param event: MouseEvent event
     */
    function handleMouseMove(event: MouseEvent) {
        const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
        const x = event.clientX - rect.left;
        const index = Math.floor((x / rect.width) * SAMPLE_COUNT);
        if (index >= 0 && index < SAMPLE_COUNT) {
            hoveredIndex = index;
            hoverX = x;
            hoverY = event.clientY - rect.top;
        }
    }

    /**
     * Hides the graph value
     */
    function handleMouseLeave() {
        hoveredIndex = null;
    }

    /**
     * Picture of a download
     * @param item: DownloadItem download
     * @return URL
     */
    function getImageUrl(item: DownloadItem) {
        if (item.kind === 'runtime') return '/proton_logo.jpg';
        const banner = (item as any).bannerMediaId || item.bannerID || null;
        const cover = (item as any).coverMediaId || item.coverID || null;
        return getBannerUrl(banner, cover);
    }

    onMount(() => {
        graphInterval = setInterval(() => {
            const sample = takeSpeedSample();
            networkHistory = [...networkHistory.slice(1), sample.net];
            diskHistory = [...diskHistory.slice(1), sample.disk];
            timeHistory = [...timeHistory.slice(1), new Date().toLocaleTimeString()];
            peakSpeedBytes = Math.max(peakSpeedBytes, sample.net, sample.disk);
        }, SAMPLE_INTERVAL_MS);
    });

    onDestroy(() => {
        if (graphInterval) clearInterval(graphInterval);
    });
</script>

<svelte:window on:click={handleWindowClick} />

<div class="downloads-container">
    <PluginArea name="downloads.top" />
    <div class="download-header-panel">
        {#if current}
            <div class="header-left-banner">
                <img src={getImageUrl(current)} alt={current.title} />
            </div>
        {/if}

        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
                class="graph-container"
                class:expanded={!current}
                on:mousemove={handleMouseMove}
                on:mouseleave={handleMouseLeave}
        >
            <div class="bars-container">
                {#each networkBars as height, i}
                    <div class="bar" class:highlighted={hoveredIndex === i} style="height: {height}%"></div>
                {/each}
            </div>

            <svg class="graph-line" preserveAspectRatio="none" viewBox="0 0 100 100">
                <polyline
                        points={diskLinePoints}
                        fill="none"
                        stroke="#5cb85c"
                        stroke-width="2"
                        vector-effect="non-scaling-stroke"
                />
            </svg>

            {#if hoveredIndex !== null}
                <div class="fream-tooltip" style="left: {hoverX}px; top: {hoverY}px;">
                    <div class="tooltip-title">{current ? current.title : $t('downloads.title')}</div>
                    <div class="tooltip-time">{timeHistory[hoveredIndex] || '--:--:--'}</div>
                    <div class="tooltip-row">
                        <span class="dot blue"></span> {$t('downloads.network')}: {formatSpeed(networkHistory[hoveredIndex])}
                    </div>
                    <div class="tooltip-row">
                        <span class="dot green"></span> {$t('downloads.drive_utilization')}: {formatSpeed(diskHistory[hoveredIndex])}
                    </div>
                </div>
                <div class="hover-cursor-line" style="left: {hoverX}px;"></div>
            {/if}
        </div>

        <div class="header-right-details">
            <div class="header-stats-row">
                <div class="stats-text">
                    <div class="stat-block">
                        <span class="stat-label"><span class="indicator-bar blue"></span> {$t('downloads.network')}</span>
                        <span class="stat-value current">{current?.status === 'active' ? current.speed : formatSpeed(0)}</span>
                    </div>
                    <div class="stat-block">
                        <span class="stat-label"><span class="indicator-bar blue"></span> {$t('downloads.maximum')}</span>
                        <span class="stat-value">{formatSpeed(peakSpeedBytes)}</span>
                    </div>
                    <div class="stat-block">
                        <span class="stat-label"><span class="indicator-line green"></span> {$t('downloads.disk')}</span>
                        <span class="stat-value">{current?.status === 'active' ? current.diskSpeed : formatSpeed(0)}</span>
                    </div>
                </div>

                <div class="download-settings-control" bind:this={settingsRef}>
                    <button
                            class="btn-settings"
                            class:open={showSettings}
                            title={$t('downloads.settings')}
                            on:click|stopPropagation={toggleSettings}
                    >⚙</button>

                    {#if showSettings}
                        <div class="settings-menu">
                            <div class="settings-menu-title">{$t('downloads.settings')}</div>

                            <label class="menu-row">
                                <span class="menu-label">{$t('downloads.parallel_threads')}</span>
                                <span class="menu-field">
                                    <input
                                            type="number"
                                            min={MIN_THREADS}
                                            max={MAX_THREADS}
                                            step="1"
                                            bind:value={threadInput}
                                            on:change={commitThreads}
                                            on:blur={commitThreads}
                                            on:keydown={handleSettingKey}
                                    />
                                    <span class="menu-unit">/ {MAX_THREADS}</span>
                                </span>
                            </label>

                            <label class="menu-row">
                                <span class="menu-label">{$t('downloads.speed_limit')}</span>
                                <span class="menu-field">
                                    <input
                                            type="number"
                                            min="0"
                                            step="1"
                                            bind:value={speedInput}
                                            on:change={commitSpeedLimit}
                                            on:blur={commitSpeedLimit}
                                            on:keydown={handleSettingKey}
                                    />
                                    <span class="menu-unit">MB/s</span>
                                </span>
                            </label>

                            <div class="settings-menu-hint">
                                {$downloadSpeedLimitMB > 0
                                    ? $t('downloads.speed_limit_hint')
                                    : $t('downloads.speed_limit_off')}
                            </div>
                            <div class="settings-menu-hint">{$t('downloads.settings_hint')}</div>
                        </div>
                    {/if}
                </div>
            </div>

            {#if current}
                <div class="progress-section">
                    <button
                            class="btn-cancel-mini"
                            title={$t('downloads.cancel')}
                            on:click={() => cancel(current.id)}
                    >
                        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><line x1="18" y1="6" x2="6" y2="18"></line><line x1="6" y1="6" x2="18" y2="18"></line></svg>
                    </button>

                    <div class="progress-labels">
                        <span class="downloading-text">{currentLabel}</span>
                    </div>

                    {#if current.status !== 'active'}
                        <div class="progress-row">
                            <div class="progress-bar-container">
                                <div class="progress-fill paused" style="width: {current.progress}%"></div>
                            </div>
                            <span class="progress-value">{formatPercent(current.progress)}</span>
                        </div>
                    {:else if current.kind === 'runtime'}
                        <div class="progress-row">
                            <div class="progress-bar-container">
                                <div class="progress-fill download" style="width: {current.progress}%"></div>
                            </div>
                            <span class="progress-value">{sizeText(current)} · {formatPercent(current.progress)}</span>
                        </div>
                    {:else if current.importSource}
                        <div class="progress-row">
                            <div class="progress-bar-container">
                                <div class="progress-fill extract" style="width: {current.progress}%"></div>
                            </div>
                            <span class="progress-value">{sizeText(current)} · {formatPercent(current.progress)}</span>
                        </div>
                    {:else}
                        <div class="progress-row" title={$t('downloads.bar_download')}>
                            <div class="progress-bar-container">
                                <div class="progress-fill download" style="width: {downloadPercent(current)}%"></div>
                            </div>
                            <span class="progress-value">{sizeText(current)}</span>
                        </div>
                        <div class="progress-row" title={$t('downloads.bar_extract')}>
                            <div class="progress-bar-container">
                                <div class="progress-fill extract" style="width: {current.progress}%"></div>
                            </div>
                            <span class="progress-value">{formatPercent(current.progress)}</span>
                        </div>
                    {/if}

                    <div class="progress-footer">
                        <span class="time-remaining">{current.timeRemaining}</span>

                        <button
                                class="btn-pause"
                                disabled={pendingIds.has(current.id)}
                                title={current.status === 'active' ? $t('downloads.pause') : $t('downloads.resume')}
                                on:click={() => togglePause(current)}
                        >
                            {current.status === 'active' ? '⏸' : '▶'}
                        </button>
                    </div>
                </div>
            {/if}
        </div>
    </div>

    <div class="download-lists">
        <div class="section-header">
            <h3>{$t('downloads.queued')} <span>({pendingItems.length})</span></h3>
            <div class="line"></div>
        </div>

        {#if pendingItems.length === 0 && !current}
            <div class="empty-text">{$t('downloads.no_queued')}</div>
        {/if}

        {#each pendingItems as item (item.id)}
            <div class="download-item queued-item">
                <img class="item-cover-img queued" src={getImageUrl(item)} alt={item.title} />
                <div class="item-details">
                    <div class="item-title">{item.title}</div>
                    <div class="item-stats">
                        <span class="downloaded">
                            {item.status === 'queued' ? $t('downloads.outstanding') : statusLabel(item, $t)}
                            · {formatGB(item.totalMB)}
                        </span>
                        {#if item.status !== 'queued'}
                            <span class="downloaded">{item.progress.toFixed(0)} %</span>
                        {/if}
                    </div>
                </div>
                <div class="item-actions">
                    <button class="btn-icon danger" title={$t('downloads.cancel')} on:click={() => cancel(item.id)}>✕</button>
                    {#if item.status === 'queued'}
                        <button class="btn-icon" title={$t('downloads.move_up')} on:click={() => downloadStore.moveUp(item.id)}>↑</button>
                    {/if}
                    <button
                            class="btn-icon"
                            disabled={pendingIds.has(item.id)}
                            title={$t('downloads.resume')}
                            on:click={() => withPending(item.id, () => downloadStore.resume(item.id))}
                    >▶</button>
                </div>
            </div>
        {/each}

        <div class="section-header" style="margin-top: 50px;">
            <h3>{$t('downloads.completed')} <span>({completedItems.length})</span></h3>
            <div class="line"></div>
            {#if completedItems.length > 0}
                <button class="btn-clear" on:click={() => downloadStore.clearCompleted()}>{$t('downloads.clear_all')}</button>
            {/if}
        </div>

        {#each completedItems as item (item.id)}
            <div class="download-item completed-item">
                <img class="item-cover-img" src={getImageUrl(item)} alt={item.title} />
                <div class="item-details">
                    <div class="item-title">{item.title}</div>
                    <div class="item-stats">
                        <span class="downloaded">{formatGB(item.totalMB)} {$t('downloads.downloaded')}</span>
                    </div>
                </div>
                {#if item.kind === 'game'}
                    <div class="item-actions">
                        <a class="btn-play" href="/screens/library/game/{item.id}">{$t('downloads.play')}</a>
                    </div>
                {/if}
            </div>
        {/each}
    </div>
</div>