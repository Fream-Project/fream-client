<script lang="ts">
    import { knownYear } from '#lib/releaseYear.ts';
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import '#lib/styles/library.css';
    import '#lib/styles/game-card.css';
    import '#lib/styles/grid-filters.css';

    import { onMount } from 'svelte';
    import { t } from 'svelte-i18n';
    import { fetchAllGames, fetchOwnedGames, getCoverUrl } from '#lib/api.ts';
    import type { GameData } from '#lib/types.ts';
    import { installedGames } from '#lib/stores/libraryStore.ts';
    import {
        librarySearchTerm,
        librarySelectedGenres,
        libraryYearQuery,
        librarySelectedPlatforms,
        libraryInstalledFilter,
        librarySortBy,
        librarySortOrder,
        showLibraryFilters,
        libraryOpenDropdown,
        cachedOwnedGamesList,
        cachedSidebarAvailableGenres,
        libraryPage,
        libraryPageSize,
        libraryPagination
    } from '#lib/stores/libraryFilterStore.ts';
    import Pagination from '#lib/components/Pagination.svelte';
    import { platformOptions, matchesPlatforms } from '#lib/platformFilter.ts';

    let gridTop: HTMLElement | undefined = $state();

    let loading = $state(true);
    let errorMsg = $state('');

    onMount(async () => {
        await loadLibrary();
    });

    /**
     * Loads the owned games
     */
    async function loadLibrary() {
        loading = true;
        errorMsg = '';

        try {
            // Real failures, no connection, HTTP errors throw, an empty library is not an error
            const [allGames, owned] = await Promise.all([fetchAllGames(), fetchOwnedGames()]);

            const ownedUUIDs = new Set(owned.map((o) => o.gameUUID));
            const ownedGamesList = allGames.filter((game) => ownedUUIDs.has(game.id));

            cachedOwnedGamesList.set(ownedGamesList);
            extractGenres(ownedGamesList);
        } catch (err) {
            console.error('Failed to load library:', err);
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
        gameList.forEach((g) => {
            if (g.genres) {
                g.genres.split(',').forEach((genre) => genreSet.add(genre.trim()));
            }
        });
        cachedSidebarAvailableGenres.set(Array.from(genreSet).sort());
    }

    /**
     * Toggles a genre filter
     * @param genre: string genre
     */
    function toggleGenreFilter(genre: string) {
        showLibraryFilters.set(true);
        librarySelectedGenres.update((list) => {
            if (list.includes(genre)) {
                return list.filter((g) => g !== genre);
            } else {
                return [...list, genre];
            }
        });
    }

    /**
     * Toggles a platform filter
     * @param id: string platform id
     */
    function togglePlatformFilter(id: string) {
        showLibraryFilters.set(true);
        librarySelectedPlatforms.update((list) => list.includes(id) ? list.filter((p) => p !== id) : [...list, id]);
    }

    let availablePlatforms = $derived(platformOptions($cachedOwnedGamesList));

    /**
     * Toggles a year filter
     * @param year: number | string year
     */
    function toggleYearFilter(year: number | string) {
        const yStr = String(year);
        showLibraryFilters.set(true);
        libraryYearQuery.update((curr) => (curr === yStr ? '' : yStr));
    }

    /**
     * Flips the sort order
     */
    function toggleSortOrder() {
        librarySortOrder.update((curr) => (curr === 'asc' ? 'desc' : 'asc'));
    }

    /**
     * Closes all dropdowns
     */
    function closeDropdowns() {
        libraryOpenDropdown.set(null);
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
     * Playtime as text
     * @param seconds: number seconds
     * @return string Text
     */
    function formatPlaytime(seconds: number): string {
        if (!seconds || seconds <= 0) return $t('game_page.never_played');
        const hours = Math.floor(seconds / 3600);
        if (hours >= 1) {
            return `${hours} ${$t('common.hours_short')}`;
        }
        const mins = Math.floor(seconds / 60);
        return `${mins} ${$t('common.mins_short')}`;
    }

    /**
     * Cover of a game
     * @param game: GameData game
     * @return string URL
     */
    function getItemCoverUrl(game: GameData): string {
        const cover = game.coverMediaId || game.coverID || null;
        return getCoverUrl(cover);
    }

    let filteredLibrary = $derived(
        $cachedOwnedGamesList
            .filter((game) => {
                const matchesSearch =
                    $librarySearchTerm === '' ||
                    game.title.toLowerCase().includes($librarySearchTerm.toLowerCase()) ||
                    (game.genres && game.genres.toLowerCase().includes($librarySearchTerm.toLowerCase()));

                const gameGenres = game.genres ? game.genres.split(',').map((g) => g.trim()) : [];
                const matchesGenres =
                    $librarySelectedGenres.length === 0 ||
                    $librarySelectedGenres.every((g) => gameGenres.includes(g));

                const matchesYear =
                    $libraryYearQuery === '' ||
                    (game.releaseYear && game.releaseYear.toString().includes($libraryYearQuery));


                const isInstalled = Boolean($installedGames[game.id]?.installed);
                let matchesInstallStatus = true;
                if ($libraryInstalledFilter === 'installed') matchesInstallStatus = isInstalled;
                if ($libraryInstalledFilter === 'not_installed') matchesInstallStatus = !isInstalled;

                return matchesSearch && matchesGenres && matchesYear && matchesPlatforms(game, $librarySelectedPlatforms) && matchesInstallStatus;
            })
            .sort((a, b) => {
                let res = 0;
                if ($librarySortBy === 'title') {
                    res = a.title.localeCompare(b.title);
                } else if ($librarySortBy === 'year') {
                    res = (Number(a.releaseYear) || 0) - (Number(b.releaseYear) || 0);
                } else if ($librarySortBy === 'playtime') {
                    res = getPlaytimeSeconds(a.id) - getPlaytimeSeconds(b.id);
                }
                return $librarySortOrder === 'desc' ? -res : res;
            })
    );

    // Other filters / sorting: back to page 1
    $effect(() => {
        libraryPagination.syncFilter(JSON.stringify([
            $librarySearchTerm, $librarySelectedGenres, $libraryYearQuery, $librarySelectedPlatforms,
            $libraryInstalledFilter, $librarySortBy, $librarySortOrder
        ]));
    });

    let pagedLibrary = $derived(
        $libraryPageSize > 0
            ? filteredLibrary.slice(($libraryPage - 1) * $libraryPageSize, $libraryPage * $libraryPageSize)
            : filteredLibrary
    );
</script>

<svelte:window onclick={closeDropdowns} />

<div class="page-container">
    <PluginArea name="library.top" />
    {#if loading && $cachedOwnedGamesList.length === 0}
        <div class="loading-state">
            <div class="spinner"></div>
            <p>{$t('catalog.loading')}</p>
        </div>
    {:else if errorMsg && $cachedOwnedGamesList.length === 0}
        <div class="error-state">
            <p>{errorMsg}</p>
            <button class="btn-action" onclick={loadLibrary}>{$t('catalog.retry')}</button>
        </div>
    {:else}
        <div class="page-header">
            <div class="page-header-titles">
                <h2>{$t('library_page.title')}</h2>
                <p class="page-subtitle">{$cachedOwnedGamesList.length === 1 ? $t('library_page.owned_count_one') : $t('library_page.owned_count', { values: { count: $cachedOwnedGamesList.length } })}</p>
            </div>

            {#if $cachedOwnedGamesList.length > 0}
                <div class="search-and-filter">
                    <div class="search-box">
                        <input
                                type="text"
                                placeholder={$t('catalog.search_placeholder')}
                                bind:value={$librarySearchTerm}
                        />
                    </div>

                    <button
                            class="btn-icon"
                            title={$t('catalog.filter')}
                            class:active={$showLibraryFilters ||
                            $librarySelectedGenres.length > 0 ||
                            $libraryYearQuery !== '' ||
                            $librarySelectedPlatforms.length > 0 ||
                            $libraryInstalledFilter !== 'all'}
                            onclick={(e) => {
                            e.stopPropagation();
                            showLibraryFilters.update((v) => !v);
                        }}
                    >
                        <svg viewBox="0 0 24 24">
                            <path
                                    d="M3 4C3 3.44772 3.44772 3 4 3H20C20.5523 3 21 3.44772 21 4V6.58579C21 6.851 20.8946 7.10536 20.7071 7.29289L14.2929 13.7071C14.1054 13.8946 14 14.149 14 14.4142V19.5C14 19.8824 13.7745 20.2227 13.419 20.3705L10.419 21.6205C9.84519 21.8596 9 21.4395 9 20.75V14.4142C9 14.149 8.89464 13.8946 8.70711 13.7071L2.29289 7.29289C2.10536 7.10536 2 6.851 2 6.58579V4C2 3.44772 2.44772 3 3 3Z"
                            />
                        </svg>
                    </button>
                </div>
            {/if}
        </div>

        {#if $showLibraryFilters}
            <div class="filter-bar">
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div class="filter-dropdown-container" onclick={(e) => e.stopPropagation()}>
                    <button
                            class="dropdown-trigger"
                            class:open={$libraryOpenDropdown === 'genre'}
                            onclick={() =>
                            libraryOpenDropdown.update((curr) => (curr === 'genre' ? null : 'genre'))}
                    >
                        <span class="selected-value">
                            {$librarySelectedGenres.length === 0
                                ? $t('catalog.all_genres')
                                : `Genres (${$librarySelectedGenres.length})`}
                        </span>
                        <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                    </button>

                    {#if $libraryOpenDropdown === 'genre'}
                        <div class="filter-dropdown-menu">
                            {#each $cachedSidebarAvailableGenres as genre}
                                <label class="filter-checkbox-item">
                                    <input
                                            type="checkbox"
                                            checked={$librarySelectedGenres.includes(genre)}
                                            onchange={() => toggleGenreFilter(genre)}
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
                            class:open={$libraryOpenDropdown === 'installed'}
                            onclick={() =>
                            libraryOpenDropdown.update((curr) => (curr === 'installed' ? null : 'installed'))}
                    >
                        <span class="selected-value">
                            {$libraryInstalledFilter === 'all'
                                ? $t('catalog.status_all')
                                : $libraryInstalledFilter === 'installed'
                                    ? $t('catalog.status_installed')
                                    : $t('catalog.status_not_installed')}
                        </span>
                        <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                    </button>

                    {#if $libraryOpenDropdown === 'installed'}
                        <div class="filter-dropdown-menu">
                            <label class="filter-checkbox-item">
                                <input
                                        type="radio"
                                        name="lib_inst"
                                        checked={$libraryInstalledFilter === 'all'}
                                        onchange={() => libraryInstalledFilter.set('all')}
                                />
                                <span>{$t('catalog.all_games_status')}</span>
                            </label>
                            <label class="filter-checkbox-item">
                                <input
                                        type="radio"
                                        name="lib_inst"
                                        checked={$libraryInstalledFilter === 'installed'}
                                        onchange={() => libraryInstalledFilter.set('installed')}
                                />
                                <span>{$t('catalog.only_installed')}</span>
                            </label>
                            <label class="filter-checkbox-item">
                                <input
                                        type="radio"
                                        name="lib_inst"
                                        checked={$libraryInstalledFilter === 'not_installed'}
                                        onchange={() => libraryInstalledFilter.set('not_installed')}
                                />
                                <span>{$t('catalog.not_installed')}</span>
                            </label>
                        </div>
                    {/if}
                </div>

                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div class="filter-dropdown-container" onclick={(e) => e.stopPropagation()}>
                    <button
                            class="dropdown-trigger"
                            class:open={$libraryOpenDropdown === 'platform'}
                            onclick={() =>
                            libraryOpenDropdown.update((curr) => (curr === 'platform' ? null : 'platform'))}
                    >
                        <span class="selected-value">
                            {$librarySelectedPlatforms.length === 0
                                ? $t('catalog.all_platforms')
                                : `${$t('catalog.platform')} (${$librarySelectedPlatforms.length})`}
                        </span>
                        <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                    </button>

                    {#if $libraryOpenDropdown === 'platform'}
                        <div class="filter-dropdown-menu">
                            {#each availablePlatforms as p (p.id)}
                                <label class="filter-checkbox-item">
                                    <input
                                            type="checkbox"
                                            checked={$librarySelectedPlatforms.includes(p.id)}
                                            onchange={() => togglePlatformFilter(p.id)}
                                    />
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
                <div class="filter-dropdown-container" onclick={(e) => e.stopPropagation()}>
                    <button
                            class="dropdown-trigger"
                            class:open={$libraryOpenDropdown === 'sort'}
                            onclick={() =>
                            libraryOpenDropdown.update((curr) => (curr === 'sort' ? null : 'sort'))}
                    >
                        <span class="selected-value">
                            {$t('catalog.sort_prefix')}: {$librarySortBy === 'title'
                            ? $t('catalog.sort_title')
                            : $librarySortBy === 'year'
                                ? $t('catalog.sort_year')
                                : $t('catalog.sort_playtime')}
                        </span>
                        <svg class="arrow" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>
                    </button>

                    {#if $libraryOpenDropdown === 'sort'}
                        <div class="filter-dropdown-menu">
                            <label class="filter-checkbox-item">
                                <input
                                        type="radio"
                                        name="lib_sort"
                                        checked={$librarySortBy === 'title'}
                                        onchange={() => librarySortBy.set('title')}
                                />
                                <span>{$t('catalog.sort_title_az')}</span>
                            </label>
                            <label class="filter-checkbox-item">
                                <input
                                        type="radio"
                                        name="lib_sort"
                                        checked={$librarySortBy === 'year'}
                                        onchange={() => librarySortBy.set('year')}
                                />
                                <span>{$t('catalog.sort_year')}</span>
                            </label>
                            <label class="filter-checkbox-item">
                                <input
                                        type="radio"
                                        name="lib_sort"
                                        checked={$librarySortBy === 'playtime'}
                                        onchange={() => librarySortBy.set('playtime')}
                                />
                                <span>{$t('catalog.sort_playtime')}</span>
                            </label>
                        </div>
                    {/if}
                </div>

                <div class="filter-input-wrapper">
                    <input
                            type="text"
                            class="filter-input-year"
                            placeholder={$t('catalog.year')}
                            bind:value={$libraryYearQuery}
                    />
                </div>

                <button
                        class="sort-direction-btn"
                        title={$t('catalog.toggle_sort_direction')}
                        onclick={toggleSortOrder}
                >
                    {#if $librarySortOrder === 'asc'}<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M8 13V3M4 7l4-4 4 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>{:else}<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M8 3v10M4 9l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>{/if}
                </button>
            </div>
        {/if}

        {#if $cachedOwnedGamesList.length === 0}
            <div class="empty-state">
                <h3>{$t('library_page.empty_title')}</h3>
                <p>{$t('library_page.empty_text')}</p>
                <a href="/screens/catalog" class="btn-action">{$t('library_page.browse_catalog')}</a>
            </div>
        {:else if filteredLibrary.length === 0}
            <div class="no-games">
                <p>{$t('catalog.no_games_found')}</p>
            </div>
        {:else}
            <div class="fream-grid" bind:this={gridTop}>
                {#each pagedLibrary as game (game.id)}
                    {@const seconds = getPlaytimeSeconds(game.id)}
                    <a href="/screens/library/game/{game.id}" class="game-card">
                        <div class="cover-wrapper">
                            {#if getItemCoverUrl(game)}
                                <img src={getItemCoverUrl(game)} alt={game.title} loading="lazy" />
                            {/if}
                            <div class="card-overlay">
                                <div class="overlay-details">
                                    <div class="overlay-genres-container">
                                        {#if game.genres}
                                            {#each game.genres.split(',') as genre}
                                                {@const trimmed = genre.trim()}
                                                <button
                                                        class="clickable-genre"
                                                        class:active={$librarySelectedGenres.includes(trimmed)}
                                                        onclick={(e) => {
                                                        e.preventDefault();
                                                        e.stopPropagation();
                                                        toggleGenreFilter(trimmed);
                                                    }}
                                                >
                                                    {trimmed}
                                                </button>
                                            {/each}
                                        {:else}
                                            <p class="overlay-genres">{$t('catalog.no_genre')}</p>
                                        {/if}
                                    </div>

                                    <div style="display: flex; gap: 6px; align-items: center; flex-wrap: wrap;">
                                        {#if knownYear(game.releaseYear)}
                                            <button
                                                    class="clickable-year"
                                                    class:active={$libraryYearQuery === String(game.releaseYear)}
                                                    onclick={(e) => {
                                                    e.preventDefault();
                                                    e.stopPropagation();
                                                    toggleYearFilter(game.releaseYear);
                                                }}
                                            >
                                                {game.releaseYear}
                                            </button>
                                        {/if}

                                        {#if seconds > 0}
                                            <span class="playtime-badge">
                                                {formatPlaytime(seconds)}
                                            </span>
                                        {/if}
                                    </div>
                                </div>
                            </div>
                        </div>

                        <div class="card-info">
                            <h1 class="game-title" title={game.title}>{game.title}</h1>
                        </div>
                    </a>
                {/each}
            </div>
            <Pagination total={filteredLibrary.length} bind:page={$libraryPage} bind:pageSize={$libraryPageSize} scrollTarget={gridTop} />
        {/if}
    {/if}
</div>