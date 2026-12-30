<script lang="ts">
    import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
    import { dialogQueue } from '#lib/dialogs.ts';

    /**
     * Shows the first open question or notice of this window, see `dialogs.ts`
     */
</script>

{#if $dialogQueue.length > 0}
    {@const request = $dialogQueue[0]}
    {#key request}
        <ConfirmDialog
                title={request.title}
                message={request.message}
                confirmLabel={request.confirmLabel}
                danger={request.danger}
                notice={request.notice}
                onConfirm={() => request.answer(true)}
                onCancel={() => request.answer(false)}
        />
    {/key}
{/if}
