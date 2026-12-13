<script lang="ts">
    import { t } from 'svelte-i18n';
    import SaveConflictDialog from '#lib/components/SaveConflictDialog.svelte';
    import { saveConflictRequest } from '#lib/saveConflicts.ts';

    /**
     * Shows this window's save conflict question at a game start, see `saveConflicts.ts`.
     */
</script>

{#if $saveConflictRequest}
    {@const request = $saveConflictRequest}
    <SaveConflictDialog
            title={request.gameTitle}
            conflicts={request.conflicts}
            remote={request.remote}
            confirmLabel={$t('saves.start_game')}
            onDecide={(decisions) => request.answer(decisions)}
            onCancel={() => request.answer(null)}
    />
{/if}
