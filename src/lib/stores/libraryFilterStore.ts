import { writable } from 'svelte/store';
import { persistedPageSize, filteredListPage } from './pagination';
import type { GameData } from '#lib/types.ts';

export const librarySearchTerm = writable<string>("");
export const librarySelectedGenres = writable<string[]>([]);
export const libraryYearQuery = writable<string>("");
/**
 * Ids of the chosen game platforms, empty for all
 */
export const librarySelectedPlatforms = writable<string[]>([]);
export const libraryInstalledFilter = writable<'all' | 'installed' | 'not_installed'>('all');
export const librarySortBy = writable<'title' | 'year' | 'playtime'>('title');
export const librarySortOrder = writable<'asc' | 'desc'>('asc');
export const showLibraryFilters = writable<boolean>(false);
export const libraryOpenDropdown = writable<'genre' | 'platform' | 'installed' | 'sort' | null>(null);

export const cachedOwnedGamesList = writable<GameData[]>([]);
export const cachedSidebarAvailableGenres = writable<string[]>([]);

/**
 * Pagination of the game grid, page size remembered across restarts
 */
export const libraryPageSize = persistedPageSize('fream_library_page_size');
export const libraryPagination = filteredListPage();
export const libraryPage = libraryPagination.page;
