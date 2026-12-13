import { writable, type Writable } from 'svelte/store';

const PAGE_SIZES = [10, 20, 50, 100, 200, 0];

/**
 * Entries per page, 0 = all, remembered across restarts in localStorage under `key`.
 */
export function persistedPageSize(key: string, fallback = 50): Writable<number> {
    let initial = fallback;
    try {
        const saved = Number(localStorage.getItem(key));
        if (localStorage.getItem(key) !== null && PAGE_SIZES.includes(saved)) initial = saved;
    } catch {
        // storage unavailable: default size
    }
    const store = writable(initial);
    store.subscribe((value) => {
        try {
            localStorage.setItem(key, String(value));
        } catch {
            // ignore
        }
    });
    return store;
}

/**
 * Current page of a filtered list. `syncFilter(signature)` goes back to page 1 when the filters changed since the
 * last call, but keeps the page when a screen is just opened again with the same filters
 */
export function filteredListPage() {
    const page = writable(1);
    let lastSignature: string | null = null;
    return {
        page,
        syncFilter(signature: string) {
            if (lastSignature !== null && lastSignature !== signature) page.set(1);
            lastSignature = signature;
        }
    };
}
