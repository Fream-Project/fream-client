<script lang="ts">
    import { knownYear } from '#lib/releaseYear.ts';
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import '#lib/styles/carousel.css';
    import '#lib/styles/game-card.css';
    import '#lib/styles/grid-filters.css';

    import { onMount, onDestroy } from 'svelte';
    import { t } from '#lib/i18n-helper.ts';
    import { fetchAllGames, getCoverUrl, getBannerUrl } from '#lib/api.ts';
    import type { GameData } from '#lib/types.ts';
    import {
        catalogSearchTerm,
        catalogSelectedGenres,
        catalogYearQuery,
        catalogSelectedPlatforms,
        catalogSortBy,
        catalogSortOrder,
        showCatalogFilters,
        catalogOpenDropdown,
        cachedCatalogGamesList,
        cachedCatalogAvailableGenres,
        catalogPage,
        catalogPageSize,
        catalogPagination
    } from '#lib/stores/catalogFilterStore.ts';
    import Pagination from '#lib/components/Pagination.svelte';
    import { platformOptions, matchesPlatforms } from '#lib/platformFilter.ts';

    let gridTop: HTMLElement;

    let loading = true;
    let errorMsg = "";

    let featuredGames: GameData[] = [];
    let activeFeaturedIndex = 0;
    let carouselInterval: ReturnType<typeof setInterval>;

    onMount(async () => {
        await loadGames();
    });

    onDestroy(() => {
        if (carouselInterval) clearInterval(carouselInterval);
    });

    /**
     * Loads all games
     */
    async function loadGames() {
        loading = true;
        errorMsg = "";

        try {
            const games = await fetchAllGames();
            cachedCatalogGamesList.set(games);
            extractGenres(games);

            featuredGames = games
                .filter(g => g.bannerMediaId || g.coverMediaId || g.bannerID || g.coverID)
                .slice(0, 5);

            if (featuredGames.length > 0) {
                startCarousel();
            }
        } catch (err) {
            console.error("Failed to load games:", err);
            errorMsg = $t('error.connection_error');
        } finally {
            loading = false;
        }
    }

    /**
     * Collects the genres for the filter
     * @param gameList: GameData[] games
     */
    function extractGenres(gameList: GameData[]) {
        const genreSet = new Set<string>();
        gameList.forEach(g => {
            if (g.genres) {
                g.genres.split(',').forEach(genre => genreSet.add(genre.trim()));
            }
        });
        cachedCatalogAvailableGenres.set(Array.from(genreSet).sort());
    }

    /**
     * Rotates the featured games
     */
    function startCarousel() {
        if (carouselInterval) clearInterval(carouselInterval);
        carouselInterval = setInterval(() => {
            if (featuredGames.length > 0) {
                activeFeaturedIndex = (activeFeaturedIndex + 1) % featuredGames.length;
            }
        }, 6000);
    }

    /**
     * Shows a featured game
     * @param index: number index
     */
    function setFeatured(index: number) {
        if (index === activeFeaturedIndex) return;
        activeFeaturedIndex = index;
        startCarousel();
    }

    /**
     * Toggles a genre filter
     * @param genre: string genre
     */
    function toggleGenreFilter(genre: string) {
        showCatalogFilters.set(true);
        catalogSelectedGenres.update(list => {
            if (list.includes(genre)) {
                return list.filter(g => g !== genre);
            } else {
                return [...list, genre];
            }
        });
    }

    /**
     * Toggles a year filter
     * @param year: number | string year
     */
    function toggleYearFilter(year: number | string) {
        const yStr = String(year);
        showCatalogFilters.set(true);
        catalogYearQuery.update(curr => curr === yStr ? "" : yStr);
    }

    /**
     * Flips the sort order
     */
    function toggleSortOrder() {
        catalogSortOrder.update(curr => curr === 'asc' ? 'desc' : 'asc');
    }

    /**
     * Closes all dropdowns
     */
    function closeDropdowns() {
        catalogOpenDropdown.set(null);
    }

    /**
     * Toggles a platform filter
     * @param id: string platform id
     */
    function togglePlatformFilter(id: string) {
        catalogSelectedPlatforms.update(list => list.includes(id) ? list.filter(p => p !== id) : [...list, id]);
    }

    $: availablePlatforms = platformOptions($cachedCatalogGamesList);

    $: filteredGames = $cachedCatalogGamesList
        .filter(game => {
            const matchesSearch = $catalogSearchTerm === "" ||
                game.title.toLowerCase().includes($catalogSearchTerm.toLowerCase()) ||
                (game.genres && game.genres.toLowerCase().includes($catalogSearchTerm.toLowerCase()));

            const gameGenres = game.genres ? game.genres.split(',').map(g => g.trim()) : [];
            const matchesGenres = $catalogSelectedGenres.length === 0 ||
                $catalogSelectedGenres.every(g => gameGenres.includes(g));

            const matchesYear = $catalogYearQuery === "" ||
                (game.releaseYear && game.releaseYear.toString().includes($catalogYearQuery));

            return matchesSearch && matchesGenres && matchesYear && matchesPlatforms(game, $catalogSelectedPlatforms);
        })
        .sort((a, b) => {
            let res = 0;
            if ($catalogSortBy === 'title') {
                res = a.title.localeCompare(b.title);
            } else if ($catalogSortBy === 'year') {
                res = (Number(a.releaseYear) || 0) - (Number(b.releaseYear) || 0);
            }
            return $catalogSortOrder === 'desc' ? -res : res;
        });

    // Other filters / sorting: back to page 1
    $: catalogPagination.syncFilter(JSON.stringify([
        $catalogSearchTerm, $catalogSelectedGenres, $catalogYearQuery, $catalogSelectedPlatforms, $catalogSortBy, $catalogSortOrder
    ]));
    $: pagedGames = $catalogPageSize > 0
        ? filteredGames.slice(($catalogPage - 1) * $catalogPageSize, $catalogPage * $catalogPageSize)
        : filteredGames;
</script>

<svelte:window on:click={closeDropdowns} />

<div class="page-container">
    <PluginArea name="catalog.top" />
    {#if loading && $cachedCatalogGamesList.length === 0}
        <div class="loading-state">
            <div class="spinner"></div>
            <p>{$t('catalog.loading')}</p>
        </div>
    {:else if errorMsg && $cachedCatalogGamesList.length === 0}
        <div class="error-state">
            <p>{errorMsg}</p>
            <button class="btn-action" on:click={loadGames}>{$t('catalog.retry')}</button>
        </div>
    {:else}

        {#if featuredGames.length > 0}
            {@const currentGame = featuredGames[activeFeaturedIndex]}
            <section class="featured-wrapper">
                <h2 class="section-title">{$t('catalog.featured_title')}</h2>
                <a href="/screens/catalog/game/{currentGame.id}" class="featured-card-link">
                    <div class="featured-card">
                        <div class="featured-media">
                            <img src={getBannerUrl(currentGame.bannerMediaId || currentGame.bannerID || null, currentGame.coverMediaId || currentGame.coverID || null)} alt={currentGame.title} />
                            <div class="media-overlay"></div>
                        </div>
                        <div class="featured-info">
                            <div>
                                <h3 class="featured-title">{currentGame.title}</h3>
                                <div class="featured-meta">
                                    {#if knownYear(currentGame.releaseYear)}
                                        <span class="release-badge">{currentGame.releaseYear}</span>
                                    {/if}
                                    {#if currentGame.genres}
                                        <span class="genres-text">{currentGame.genres}</span>
                                    {/if}
                                </div>
                                <p class="featured-description">{currentGame.description || $t('catalog.no_description')}</p>
                            </div>
                        </div>
                    </div>
                </a>
                <div class="carousel-nav">
                    {#each featuredGames as game, i}
                        <button class="carousel-dot" class:active={i === activeFeaturedIndex} on:click={() => setFeatured(i)}>
                            <span class="dot-title">{game.title}</span>
                        </button>
                    {/each}
                </div>
            </section>
        {/if}

        <section class="catalog-grid-section" bind:this={gridTop}>
            <div class="page-header">
                <div class="page-header-titles">
                    <h2>{$t('catalog.all_games')} ({filteredGames.length})</h2>
                </div>

                <div class="search-and-filter">
                    <div class="search-box">
                        <input type="text" placeholder={$t('catalog.search_placeholder')} bind:value={$catalogSearchTerm} />
                    </div>

                    <button
                            class="btn-icon"
                            title={$t('catalog.filter')}
                            class:active={$showCatalogFilters || $catalogSelectedGenres.length > 0 || $catalogYearQuery !== "" || $catalogSelectedPlatforms.length > 0}
                            on:click|stopPropagation={() => showCatalogFilters.update(v => !v)}
                    >
                        <svg viewBox="0 0 24 24">
                            <path d="M3 4C3 3.44772 3.44772 3 4 3H20C20.5523 3 21 3.44772 21 4V6.58579C21 6.851 20.8946 7.10536 20.7071 7.29289L14.2929 13.7071C14.1054 13.8946 14 14.149 14 14.4142V19.5C14 19.8824 13.7745 20.2227 13.419 20.3705L10.419 21.6205C9.84519 21.8596 9 21.4395 9 20.75V14.4142C9 14.149 8.89464 13.8946 8.70711 13.7071L2.29289 7.29289C2.10536 7.10536 2 6.851 2 6.58579V4C2 3.44772 2.44772 3 3 3Z"/>
                        </svg>
                    </button>
                </div>
            </div>

            {#if $showCatalogFilters}
                <div class="filter-bar">
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <div class="filter-dropdown-container" on:click|stopPropagation>
                        <button class="dropdown-trigger" class:open={$catalogOpenDropdown === 'genre'} on:click={() => catalogOpenDropdown.update(c => c === 'genre' ? null : 'genre')}>
                            <span class="selected-value">
                                {$catalogSelectedGenres.length === 0 ? $t('catalog.all_genres') : `Genres (${$catalogSelectedGenres.length})`}
                            </span>
                            <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                        </button>

                        {#if $catalogOpenDropdown === 'genre'}
                            <div class="filter-dropdown-menu">
                                {#each $cachedCatalogAvailableGenres as genre}
                                    <label class="filter-checkbox-item">
                                        <input
                                                type="checkbox"
                                                checked={$catalogSelectedGenres.includes(genre)}
                                                on:change={() => toggleGenreFilter(genre)}
                                        />
                                        <span>{genre}</span>
                                    </label>
                                {/each}
                            </div>
                        {/if}
                    </div>

                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <div class="filter-dropdown-container" on:click|stopPropagation>
                        <button class="dropdown-trigger" class:open={$catalogOpenDropdown === 'platform'} on:click={() => catalogOpenDropdown.update(c => c === 'platform' ? null : 'platform')}>
                            <span class="selected-value">
                                {$catalogSelectedPlatforms.length === 0
                                    ? $t('catalog.all_platforms')
                                    : `${$t('catalog.platform')} (${$catalogSelectedPlatforms.length})`}
                            </span>
                            <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                        </button>

                        {#if $catalogOpenDropdown === 'platform'}
                            <div class="filter-dropdown-menu">
                                {#each availablePlatforms as p (p.id)}
                                    <label class="filter-checkbox-item">
                                        <input type="checkbox" checked={$catalogSelectedPlatforms.includes(p.id)} on:change={() => togglePlatformFilter(p.id)} />
                                        <span>{p.name}</span>
                                    </label>
                                {:else}
                                    <span class="filter-empty">{$t('catalog.no_platforms')}</span>
                                {/each}
                            </div>
                        {/if}
                    </div>

                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <div class="filter-dropdown-container" on:click|stopPropagation>
                        <button class="dropdown-trigger" class:open={$catalogOpenDropdown === 'sort'} on:click={() => catalogOpenDropdown.update(c => c === 'sort' ? null : 'sort')}>
                            <span class="selected-value">
                                {$t('catalog.sort_prefix')}: {$catalogSortBy === 'title' ? $t('catalog.sort_title') : $t('catalog.sort_year')}
                            </span>
                            <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                        </button>

                        {#if $catalogOpenDropdown === 'sort'}
                            <div class="filter-dropdown-menu">
                                <label class="filter-checkbox-item">
                                    <input type="radio" name="catalog_sort" checked={$catalogSortBy === 'title'} on:change={() => catalogSortBy.set('title')} />
                                    <span>{$t('catalog.sort_title_az')}</span>
                                </label>
                                <label class="filter-checkbox-item">
                                    <input type="radio" name="catalog_sort" checked={$catalogSortBy === 'year'} on:change={() => catalogSortBy.set('year')} />
                                    <span>{$t('catalog.sort_year')}</span>
                                </label>
                            </div>
                        {/if}
                    </div>

                    <div class="filter-input-wrapper">
                        <input
                                type="text"
                                class="filter-input-year"
                                placeholder={$t('catalog.year')}
                                bind:value={$catalogYearQuery}
                        />
                    </div>

                    <button class="sort-direction-btn" title={$t('catalog.toggle_sort_direction')} on:click={toggleSortOrder}>
                        {#if $catalogSortOrder === 'asc'}<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M8 13V3M4 7l4-4 4 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>{:else}<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M8 3v10M4 9l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>{/if}
                    </button>
                </div>
            {/if}

            {#if filteredGames.length === 0}
                <div class="no-games">
                    <p>{$t('catalog.no_games_found')}</p>
                </div>
            {:else}
                <div class="fream-grid">
                    {#each pagedGames as game (game.id)}
                        <a href="/screens/catalog/game/{game.id}" class="game-card">
                            <div class="cover-wrapper">
                                {#if game.coverMediaId || game.coverID}
                                    <img src={getCoverUrl(game.coverMediaId || game.coverID || null)} alt={game.title} loading="lazy" />
                                {/if}
                                <div class="card-overlay">
                                    <div class="overlay-details">
                                        <div class="overlay-genres-container">
                                            {#if game.genres}
                                                {#each game.genres.split(',') as genre}
                                                    {@const trimmed = genre.trim()}
                                                    <button
                                                            class="clickable-genre"
                                                            class:active={$catalogSelectedGenres.includes(trimmed)}
                                                            on:click|preventDefault|stopPropagation={() => toggleGenreFilter(trimmed)}
                                                    >
                                                        {trimmed}
                                                    </button>
                                                {/each}
                                            {:else}
                                                <p class="overlay-genres">{$t('catalog.no_genre')}</p>
                                            {/if}
                                        </div>

                                        {#if knownYear(game.releaseYear)}
                                            <button
                                                    class="clickable-year"
                                                    class:active={$catalogYearQuery === String(game.releaseYear)}
                                                    on:click|preventDefault|stopPropagation={() => toggleYearFilter(game.releaseYear)}
                                            >
                                                {game.releaseYear}
                                            </button>
                                        {/if}
                                    </div>
                                </div>
                            </div>
                            <div class="card-info">
                                <h1 class="game-title" title={game.title}>{game.title}</h1>
                            </div>
                        </a>
                    {/each}
                </div>
                <Pagination total={filteredGames.length} bind:page={$catalogPage} bind:pageSize={$catalogPageSize} scrollTarget={gridTop} />
            {/if}
        </section>

    {/if}
</div>