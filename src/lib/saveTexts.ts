import type { EntrySyncStatus, ResolvedSaveEntry, SaveEntryError } from '#lib/types.ts';

/**
 * `$t` of svelte-i18n
 */
type Translate = (key: string, options?: { values?: Record<string, string | number> }) => string;

/**
 * Who shares an entry's archive, e.g. "for all games with key emulator", plus "this device only".
 */
export function bindingText(t: Translate, entry: Pick<ResolvedSaveEntry, 'binding' | 'shareKey' | 'perDevice'>): string {
    const key = entry.shareKey ?? '';
    const base =
        entry.binding === 'GLOBAL'
            ? t('saves.binding.GLOBAL', { values: { key } })
            : entry.binding === 'GROUP'
                ? t('saves.binding.GROUP', { values: { key } })
                : t('saves.binding.GAME');
    return entry.perDevice ? `${base} · ${t('saves.binding.per_device')}` : base;
}

/**
 * Text of an entry error
 * @param t: Translate translate function
 * @param error: SaveEntryError error
 * @return string Text
 */
export function entryErrorText(t: Translate, error: SaveEntryError): string {
    switch (error.code) {
        case 'unknownPlaceholder':
        case 'prefixDisabled':
            return t(`saves.error.${error.code}`, { values: { placeholder: error.placeholder } });
        case 'notAbsolute':
        case 'parentSegment':
        case 'outsideRoots':
        case 'isRoot':
            return t(`saves.error.${error.code}`, { values: { path: error.path } });
        case 'overlap':
            return t('saves.error.overlap', { values: { other: error.other } });
        case 'needsExecutor':
        case 'missingShareKey':
            return t(`saves.error.${error.code}`);
    }
}

/**
 * Text of a sync status
 * @param t: Translate translate function
 * @param status: EntrySyncStatus status
 * @return string Text
 */
export function statusText(t: Translate, status: EntrySyncStatus): string {
    switch (status.status) {
        case 'conflict':
            return t(status.pending ? 'saves.status.conflict_pending' : 'saves.status.conflict');
        case 'invalid':
            return entryErrorText(t, status.error);
        case 'error':
            return status.message.startsWith('KIND_MISMATCH')
                ? t('saves.status.kind_mismatch')
                : `${t('saves.status.error')}: ${status.message}`;
        default:
            return t(`saves.status.${status.status}`);
    }
}
