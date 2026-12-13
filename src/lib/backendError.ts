import { get } from 'svelte/store';
import { t } from 'svelte-i18n';

/**
 * Rust commands return stable English error codes, e.g. `ERR_NOT_IN_VIRTUAL_LAN` instead of
 * user-facing text. This maps such a code to the translated message from `backend_errors.*`;
 * anything else, technical English errors is returned unchanged
 * @param err: unknown
 * @return string
 */
export function translateBackendError(err: unknown): string {
    const raw = String(err ?? '').replace(/^Error:\s*/, '').trim();
    const code = raw.match(/\bERR_[A-Z0-9_]+\b/)?.[0];
    if (code) {
        const key = `backend_errors.${code}`;
        const translated = get(t)(key);
        if (translated && translated !== key) return translated;
    }
    return raw;
}
