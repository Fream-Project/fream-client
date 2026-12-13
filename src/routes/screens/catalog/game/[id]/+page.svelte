<script lang="ts">
    import { displayYear } from '#lib/releaseYear.ts';
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import PluginSlot from '#lib/components/plugins/PluginSlot.svelte';
    import { can } from '#lib/stores/permissionStore.ts';
    import '#lib/styles/catalog-game.css';
    import '#lib/styles/game-detail.css';
    import CommentsSection from '#lib/components/CommentsSection.svelte';

    import { page } from '$app/state';
    import { onMount, onDestroy } from 'svelte';
    import { hostOsName } from '#lib/platformFilter.ts';
    import { t } from '#lib/i18n-helper.ts';
    import {
        fetchGameById, fetchOwnedGames, buyGame,
        getCoverUrl, getBannerUrl
    } from '#lib/api.ts';
    import { getAuthorizedMediaUrl } from '#lib/media.ts';
    import { releaseMedia } from '#lib/videoLoop.ts';
    import type { GameData } from '#lib/types.ts';
    import ImageModal from '#lib/components/ImageModal.svelte';

    let activeModalImage = $state<string | null>(null);

    /**
     * Picture or video of the gallery
     */
    interface MediaGalleryItem {
        id: string;
        type: 'image' | 'video';
        url: string;
    }

    const gameId = page.params.id ?? '';
    let game = $state<GameData | null>(null);
    let isOwned = $state(false);
    let loading = $state(true);
    let processingBuy = $state(false);
    let errorMsg = $state("");
    let successMsg = $state("");

    let isDescExpanded = $state(false);

    let galleryItems = $state<MediaGalleryItem[]>([]);
    let activeMediaIndex = $state(0);

    let videoVolume = $state(0.5);
    let isMuted = $state(false);

    let thumbContainerRef = $state<HTMLDivElement | null>(null);
    let thumbScrollLeft = $state(0);
    let thumbScrollWidth = $state(1);
    let thumbClientWidth = $state(1);
    let isScrollTicking = false;

    let isSystemCompatible = $state(false);
    let allSupportedOS = $state("");
    let hasWindows = $state(false);
    let hasMac = $state(false);
    let hasLinux = $state(false);

    let sliderTrackRef = $state<HTMLDivElement | null>(null);
    let isDraggingSlider = false;
    let resizeObserver: ResizeObserver | null = null;

    let gameSizeGB = $derived(game?.mntSize ? (parseFloat(game.mntSize) / 1024).toFixed(2) : "0.00");
    let needsDescTruncation = $derived((game?.description?.length ?? 0) > 200);
    let hasAnyOS = $derived(hasWindows || hasMac || hasLinux);

    let handleWidthPercent = $derived(Math.min(100, Math.max(12, (thumbClientWidth / thumbScrollWidth) * 100)));
    let maxScrollLeft = $derived(thumbScrollWidth - thumbClientWidth);
    let handleLeftPercent = $derived(maxScrollLeft > 0 ? (thumbScrollLeft / maxScrollLeft) * (100 - handleWidthPercent) : 0);

    onMount(async () => {
        const savedVol = localStorage.getItem('store_video_volume');
        if (savedVol !== null) videoVolume = parseFloat(savedVol);

        const savedMuted = localStorage.getItem('store_video_muted');
        if (savedMuted !== null) isMuted = savedMuted === 'true';

        await loadData();

        if (thumbContainerRef) {
            resizeObserver = new ResizeObserver(() => {
                updateThumbScrollInfoThrottled();
            });
            resizeObserver.observe(thumbContainerRef);
        }
    });

    onDestroy(() => {
        if (resizeObserver) resizeObserver.disconnect();
    });

    /**
     * Updates the thumb slider
     */
    function handleResize() {
        updateThumbScrollInfo();
    }

    /**
     * Starts dragging the slider
     * @param e: PointerEvent event
     */
    function handleSliderPointerDown(e: PointerEvent) {
        if (!sliderTrackRef || !thumbContainerRef) return;
        isDraggingSlider = true;

        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        updateScrollFromPointer(e);
    }

    /**
     * Drags the slider
     * @param e: PointerEvent event
     */
    function handleSliderPointerMove(e: PointerEvent) {
        if (!isDraggingSlider) return;
        updateScrollFromPointer(e);
    }

    /**
     * Ends dragging
     * @param e: PointerEvent event
     */
    function handleSliderPointerUp(e: PointerEvent) {
        if (isDraggingSlider) {
            isDraggingSlider = false;
            try {
                (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
            } catch {}
        }
    }

    /**
     * Scrolls the thumbs to the pointer
     * @param e: PointerEvent event
     */
    function updateScrollFromPointer(e: PointerEvent) {
        if (!sliderTrackRef || !thumbContainerRef) return;
        const rect = sliderTrackRef.getBoundingClientRect();
        const clickX = Math.max(0, Math.min(e.clientX - rect.left, rect.width));
        const percentage = clickX / rect.width;

        const maxScroll = thumbContainerRef.scrollWidth - thumbContainerRef.clientWidth;
        thumbContainerRef.scrollLeft = percentage * maxScroll;
        updateThumbScrollInfo();
    }

    /**
     * Loads game and owned state
     */
    async function loadData() {
        loading = true;
        errorMsg = "";
        try {
            const [gameData, ownedGames] = await Promise.all([
                fetchGameById(gameId),
                fetchOwnedGames()
            ]);

            game = gameData;
            isOwned = ownedGames.some(og => og.gameUUID === gameId);

            setupGallery(game);
            checkCompatibility(game);
        } catch (err) {
            console.error("Error loading game data:", err);
            errorMsg = $t('error.connection_error');
        } finally {
            loading = false;
        }
    }

    /**
     * Builds the gallery of a game
     * @param gameData: GameData game
     */
    function setupGallery(gameData: GameData) {
        const items: MediaGalleryItem[] = [];

        if (gameData.trailerMediaIds && gameData.trailerMediaIds.length > 0) {
            gameData.trailerMediaIds.forEach(mediaId => {
                items.push({
                    id: mediaId,
                    type: 'video',
                    url: getAuthorizedMediaUrl(mediaId)
                });
            });
        }

        if (gameData.screenshotMediaIds && gameData.screenshotMediaIds.length > 0) {
            gameData.screenshotMediaIds.forEach(mediaId => {
                items.push({
                    id: mediaId,
                    type: 'image',
                    url: getAuthorizedMediaUrl(mediaId)
                });
            });
        }

        if (items.length === 0) {
            items.push({
                id: 'banner',
                type: 'image',
                url: getBannerUrl(gameData.bannerMediaId || gameData.bannerID || null, gameData.coverMediaId || gameData.coverID || null)
            });
        }

        galleryItems = items;
        activeMediaIndex = 0;

        setTimeout(() => {
            updateThumbScrollInfo();
        }, 50);
    }

    /**
     * Shows a gallery item
     * @param index: number index
     */
    function selectMedia(index: number) {
        if (activeMediaIndex === index) return;
        activeMediaIndex = index;

        if (thumbContainerRef && thumbContainerRef.children[index]) {
            (thumbContainerRef.children[index] as HTMLElement).scrollIntoView({
                behavior: 'smooth',
                block: 'nearest',
                inline: 'center'
            });
        }
    }

    /**
     * Shows the next item
     * @param e: Event click event
     */
    function nextMedia(e?: Event) {
        if (e) e.stopPropagation();
        if (galleryItems.length === 0) return;
        selectMedia((activeMediaIndex + 1) % galleryItems.length);
    }

    /**
     * Shows the previous item
     * @param e: Event click event
     */
    function prevMedia(e?: Event) {
        if (e) e.stopPropagation();
        if (galleryItems.length === 0) return;
        selectMedia((activeMediaIndex - 1 + galleryItems.length) % galleryItems.length);
    }

    /**
     * Remembers the video volume
     * @param e: Event event
     */
    function handleVolumeChange(e: Event) {
        const video = e.currentTarget as HTMLVideoElement;
        videoVolume = video.volume;
        isMuted = video.muted;
        localStorage.setItem('store_video_volume', videoVolume.toString());
        localStorage.setItem('store_video_muted', isMuted.toString());
    }

    /**
     * Updates the slider once per frame
     */
    function updateThumbScrollInfoThrottled() {
        if (!isScrollTicking) {
            requestAnimationFrame(() => {
                updateThumbScrollInfo();
                isScrollTicking = false;
            });
            isScrollTicking = true;
        }
    }

    /**
     * Updates the slider
     */
    function updateThumbScrollInfo() {
        if (thumbContainerRef) {
            thumbScrollLeft = thumbContainerRef.scrollLeft;
            thumbScrollWidth = thumbContainerRef.scrollWidth || 1;
            thumbClientWidth = thumbContainerRef.clientWidth || 1;
        }
    }

    /**
     * Checks if the game runs on this device
     * @param gameData: GameData game
     */
    function checkCompatibility(gameData: GameData) {
        if (!gameData.gameExecutors || Object.keys(gameData.gameExecutors).length === 0) return;
        const executors = Object.values(gameData.gameExecutors);

        const osList = executors.map(e => (e.hostOs || e.name || '').toLowerCase().replace('_', ''));
        hasWindows = osList.some(os => os.includes('windows'));
        hasMac = osList.some(os => os.includes('macos'));
        hasLinux = osList.some(os => os.includes('linux'));

        const userAgent = window.navigator.userAgent.toLowerCase();
        let currentOS = "unknown";
        if (userAgent.includes("linux")) currentOS = "linux";
        else if (userAgent.includes("mac")) currentOS = "macos";
        else if (userAgent.includes("win")) currentOS = "windows";

        allSupportedOS = [...new Set(executors.map(e => hostOsName(e.hostOs) || e.name))].join(', ');
        isSystemCompatible = osList.some(os => os.includes(currentOS));
    }

    /**
     * Adds the game to the user
     */
    async function handleBuy() {
        if (!game || isOwned || processingBuy) return;
        processingBuy = true;
        errorMsg = "";

        try {
            await buyGame(game.id);
            isOwned = true;
            successMsg = $t('game_page.added_success');
        } catch (err: any) {
            console.error("Failed to claim game:", err);
            errorMsg = err.message || $t('error.buy_game');
        } finally {
            processingBuy = false;
        }
    }
</script>

<svelte:window onresize={handleResize} />

<div class="page-container">
    <a href="/screens/catalog" class="back-link">{$t('game_page.back_to_catalog')}</a>

    {#if loading}
        <div class="loading-state">
            <div class="spinner"></div>
            <p>{$t('catalog.loading')}</p>
        </div>
    {:else if errorMsg && !game}
        <div class="error-state">
            <p>{errorMsg}</p>
        </div>
    {:else if game}
        <div class="store-game-header">
            <h1 class="store-game-title">{game.title}</h1>
        </div>

        <div class="store-hero-grid">
            <div class="store-media-main">
                {#if galleryItems.length > 0}
                    {@const activeItem = galleryItems[activeMediaIndex]}
                    <div class="media-stage">
                        {#if activeItem.type === 'image'}
                            <!-- svelte-ignore a11y_click_events_have_key_events -->
                            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
                            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                            <img
                                    src={activeItem.url}
                                    alt={game.title}
                                    class="gallery-main-image"
                                    tabindex="0"
                                    onclick={() => activeModalImage = activeItem.url}
                            />
                        {:else if activeItem.type === 'video'}
                            {#key activeItem.url}
                                <video
                                        src={activeItem.url}
                                        controls
                                        preload="metadata"
                                        playsinline
                                        class="gallery-video-player"
                                        bind:volume={videoVolume}
                                        bind:muted={isMuted}
                                        onvolumechange={handleVolumeChange}
                                        use:releaseMedia
                                >
                                    <track kind="captions" />
                                </video>
                            {/key}
                        {/if}

                        {#if galleryItems.length > 1}
                            <button class="stage-nav-arrow prev" onclick={prevMedia} aria-label={$t('game_page.media_prev')}>
                                <svg viewBox="0 0 24 24"><path fill="currentColor" d="M15.41 7.41L14 6l-6 6 6 6 1.41-1.41L10.83 12z"/></svg>
                            </button>
                            <button class="stage-nav-arrow next" onclick={nextMedia} aria-label={$t('game_page.media_next')}>
                                <svg viewBox="0 0 24 24"><path fill="currentColor" d="M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z"/></svg>
                            </button>
                        {/if}
                    </div>
                {/if}

                {#if galleryItems.length > 1}
                    <div class="gallery-thumbnails-wrapper">
                        <div
                                class="gallery-thumbnails"
                                bind:this={thumbContainerRef}
                                onscroll={updateThumbScrollInfoThrottled}
                        >
                            {#each galleryItems as item, idx}
                                <button
                                        class="thumb-btn"
                                        class:active={idx === activeMediaIndex}
                                        onclick={() => selectMedia(idx)}
                                >
                                    {#if item.type === 'video'}
                                        <video
                                                src="{item.url}#t=0.001"
                                                preload="metadata"
                                                muted
                                                playsinline
                                                class="thumb-media"
                                        >
                                            <track kind="captions" />
                                        </video>
                                        <div class="video-thumb-overlay">
                                            <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true"><path fill="currentColor" d="M8 5v14l11-7z"/></svg>
                                        </div>
                                    {:else}
                                        <img src={item.url} alt="Thumbnail" class="thumb-media" />
                                    {/if}
                                </button>
                            {/each}
                        </div>

                        <div class="thumb-slider-bar">
                            <button class="slider-btn" onclick={prevMedia} aria-label={$t('game_page.media_prev')}>
                                <svg viewBox="0 0 24 24"><path fill="currentColor" d="M15.41 7.41L14 6l-6 6 6 6 1.41-1.41L10.83 12z"/></svg>
                            </button>

                            <!-- svelte-ignore a11y_no_static_element_interactions -->
                            <div
                                    class="slider-track"
                                    role="region"
                                    aria-label="Media slider track"
                                    bind:this={sliderTrackRef}
                                    onpointerdown={handleSliderPointerDown}
                                    onpointermove={handleSliderPointerMove}
                                    onpointerup={handleSliderPointerUp}
                                    onpointercancel={handleSliderPointerUp}
                            >
                                <div
                                        class="slider-thumb"
                                        style="width: {handleWidthPercent}%; left: {handleLeftPercent}%;"
                                ></div>
                            </div>

                            <button class="slider-btn" onclick={nextMedia} aria-label={$t('game_page.media_next')}>
                                <svg viewBox="0 0 24 24"><path fill="currentColor" d="M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z"/></svg>
                            </button>
                        </div>
                    </div>
                {/if}
            </div>

            <div class="store-summary-sidebar">
                <div>
                    <img class="store-summary-cover" src={getBannerUrl(game.bannerMediaId || game.bannerID || null, game.coverMediaId || game.coverID || null)} alt={game.title} />
                    <p class="store-summary-desc" class:expanded={isDescExpanded}>
                        {game.description || $t('catalog.no_description')}
                    </p>
                    {#if needsDescTruncation}
                        <button class="btn-toggle-desc" onclick={() => isDescExpanded = !isDescExpanded}>
                            {isDescExpanded ? $t('game_page.show_less') : $t('game_page.show_more')}
                        </button>
                    {/if}
                </div>

                <div class="store-meta-list">
                    <div class="store-meta-row">
                        <span class="store-meta-label">{$t('game_page.release')}:</span>
                        <span class="store-meta-value">{displayYear(game.releaseYear)}</span>
                    </div>
                    {#if game.rating}
                        <div class="store-meta-row">
                            <span class="store-meta-label">{$t('game_page.rating')}:</span>
                            <span class="store-meta-value rating-text">★ {game.rating.toFixed(1)} / 100</span>
                        </div>
                    {/if}
                    <div class="store-meta-row size-hint" title={$t('game_page.download_size_hint')}>
                        <span class="store-meta-label">{$t('game_page.download_size')}:</span>
                        <span class="store-meta-value">{gameSizeGB} GB</span>
                    </div>
                </div>
            </div>
        </div>

        <div class="store-layout-grid">
            <div class="store-main-column">
                <div class="purchase-banner">
                    <h3 class="purchase-title">
                        {game.title}
                    </h3>

                    <div class="purchase-action-box" class:no-icons={!hasAnyOS}>
                        {#if hasAnyOS}
                            <div class="platform-icons">
                                {#if hasWindows}
                                    <img src="/icon_windows.png" alt="Windows" class="platform-icon-img" title="Windows" />
                                {/if}
                                {#if hasMac}
                                    <img src="/icon_macos.png" alt="MacOS" class="platform-icon-img" title="macOS" />
                                {/if}
                                {#if hasLinux}
                                    <img src="/icon_linux.png" alt="Linux" class="platform-icon-img" title="Linux" />
                                {/if}
                            </div>
                        {/if}

                        {#if isOwned}
                            <a href="/screens/library/game/{game.id}" class="btn-in-library">
                                ✓ {$t('game_page.in_library')}
                            </a>
                        {:else}
                            <button class="btn-buy-green" onclick={handleBuy} disabled={processingBuy || !$can('game.acquire')}
                                    title={$can('game.acquire') ? '' : $t('common.no_permission')}>
                                {processingBuy ? $t('game_page.adding') : $t('game_page.add_to_library')}
                            </button>
                        {/if}
                    </div>
                </div>

                {#if successMsg}
                    <div class="alert success">{successMsg}</div>
                {/if}
                {#if errorMsg}
                    <div class="alert error">{errorMsg}</div>
                {/if}

                {#if gameId}
                    <PluginArea name="catalog.game.bottom" context={{ gameId: gameId }} />
                    <PluginSlot name="gamePanel" context={{ gameId: gameId, view: 'catalog' }} />
                    <CommentsSection targetUUID={gameId} />
                {/if}
            </div>

            <div class="store-sidebar-column">
                {#if game.genres}
                    <div class="tags-box">
                        <h4 class="box-header-title">{$t('game_page.genres')}</h4>
                        <div class="tags-flex">
                            {#each game.genres.split(',') as genre}
                                <span class="tag genre">{genre.trim()}</span>
                            {/each}
                        </div>
                    </div>
                {/if}

                <div class="compatibility-box">
                    <h4 class="box-header-title">{$t('game_page.platform')}</h4>
                    <p class="platform-text-name">{game.platformName || '—'}</p>

                    <div class="box-divider"></div>

                    <h4 class="box-header-title">{$t('game_page.platforms')}</h4>

                    <p class="platform-text-name">
                        {allSupportedOS || '—'}
                    </p>

                    <div class="box-divider"></div>

                    {#if isSystemCompatible}
                        <div class="compat-status success">
                            <span class="icon">✓</span>
                            <span>{$t('game_page.compatible')}</span>
                        </div>
                    {:else}
                        <div class="compat-status warning">
                            <span class="icon">!</span>
                            <span>{$t('game_page.not_compatible')}</span>
                        </div>
                    {/if}
                </div>
            </div>
        </div>
        <ImageModal imageUrl={activeModalImage} onClose={() => activeModalImage = null} />
    {/if}
</div>