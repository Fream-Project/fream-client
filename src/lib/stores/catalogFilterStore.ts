import { writable } from 'svelte/store';
import { persistedPageSize, filteredListPage } from './pagination';
import type { GameData } from '#lib/types.ts';

export const catalogSearchTerm = writable<string>("");
export const catalogSelectedGenres = writable<string[]>([]);
export const catalogYearQuery = writable<string>("");
/**
 * Ids of the chosen game platforms, empty for all
 */
export const catalogSelectedPlatforms = writable<string[]>([]);
export const catalogSortBy = writable<'title' | 'year'>('title');
export const catalogSortOrder = writable<'asc' | 'desc'>('asc');
export const showCatalogFilters = writable<boolean>(false);
export const catalogOpenDropdown = writable<'genre' | 'platform' | 'sort' | null>(null);

export const cachedCatalogGamesList = writable<GameData[]>([]);
export const cachedCatalogAvailableGenres = writable<string[]>([]);

/**
 * Pagination of the game grid, page size remembered across restarts
 */
export const catalogPageSize = persistedPageSize('fream_catalog_page_size');
export const catalogPagination = filteredListPage();
export const catalogPage = catalogPagination.page;
