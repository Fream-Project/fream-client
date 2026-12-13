<script lang="ts">
    import { t } from 'svelte-i18n';
    import { onMount } from 'svelte';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import { userSummaries, resolveUsers } from '#lib/users.ts';

    /**
     * Pick friends through a search field, chat creation, lobby invites, click a friend to select or deselect;
     * the selection shows as chips above the list
     */
    let {
        friendIds,
        excludeIds = [],
        title,
        subtitle = undefined,
        confirmLabel,
        busy = false,
        onConfirm,
        onCancel
    }: {
        friendIds: string[];
        excludeIds?: string[];
        title: string;
        subtitle?: string;
        confirmLabel: string;
        busy?: boolean;
        onConfirm: (ids: string[]) => void;
        onCancel: () => void;
    } = $props();

    let query = $state('');
    let selected = $state<string[]>([]);
    let searchInput: HTMLInputElement | undefined = $state();

    const candidates = $derived(friendIds.filter((id) => !excludeIds.includes(id)));

    const visible = $derived.by(() => {
        const q = query.trim().toLowerCase();
        return candidates
            .map((id) => ({ id, name: $userSummaries[id]?.name ?? '' }))
            .filter((f) => !q || f.name.toLowerCase().includes(q))
            .sort((a, b) => a.name.localeCompare(b.name));
    });

    onMount(() => {
        void resolveUsers(friendIds);
        searchInput?.focus();
    });

    /**
     * Selects or unselects a friend
     * @param id: string user id
     */
    function toggle(id: string) {
        selected = selected.includes(id) ? selected.filter((s) => s !== id) : [...selected, id];
    }

    /**
     * Closes on Escape
     * @param e: KeyboardEvent event
     */
    function onKeydown(e: KeyboardEvent) {
        if (e.key === 'Escape') onCancel();
        if (e.key === 'Enter' && visible.length === 1 && !selected.includes(visible[0].id)) {
            toggle(visible[0].id);
            query = '';
        }
    }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="fp-backdrop" onclick={onCancel}>
    <div class="fp-box" onclick={(e) => e.stopPropagation()} role="dialog" tabindex="-1" aria-modal="true" aria-label={title}>
        <div class="fp-header">
            <h3>{title}</h3>
            {#if subtitle}<p>{subtitle}</p>{/if}
        </div>

        <div class="fp-search">
            <svg class="fp-search-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                <circle cx="11" cy="11" r="7"/>
                <path d="M20 20l-3.5-3.5" stroke-linecap="round"/>
            </svg>
            <input
                    bind:this={searchInput}
                    type="text"
                    placeholder={$t('friend_picker.search_placeholder')}
                    bind:value={query}
                    onkeydown={onKeydown}
            />
        </div>

        {#if selected.length > 0}
            <div class="fp-chips">
                {#each selected as id (id)}
                    <button type="button" class="fp-chip" onclick={() => toggle(id)} title={$t('friend_picker.remove')}>
                        <UserAvatar userId={id} size={18} />
                        <span>{$userSummaries[id]?.name ?? ''}</span>
                        <svg viewBox="0 0 12 12" width="9" height="9" aria-hidden="true">
                            <path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>
                        </svg>
                    </button>
                {/each}
            </div>
        {/if}

        <div class="fp-list">
            {#if candidates.length === 0}
                <div class="fp-empty">{$t('friend_picker.no_friends')}</div>
            {:else if visible.length === 0}
                <div class="fp-empty">{$t('friend_picker.no_match')}</div>
            {:else}
                {#each visible as friend (friend.id)}
                    {@const isSelected = selected.includes(friend.id)}
                    <button type="button" class="fp-row" class:selected={isSelected} onclick={() => toggle(friend.id)}>
                        <UserAvatar userId={friend.id} size={32} />
                        <span class="fp-name">{friend.name}</span>
                        <span class="fp-check" aria-hidden="true">
                            {#if isSelected}
                                <svg viewBox="0 0 16 16" width="14" height="14">
                                    <path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>
                                </svg>
                            {/if}
                        </span>
                    </button>
                {/each}
            {/if}
        </div>

        <div class="fp-actions">
            <span class="fp-count">
                {#if selected.length > 0}{$t('friend_picker.selected', { values: { count: selected.length } })}{/if}
            </span>
            <button type="button" class="fp-btn" onclick={onCancel}>{$t('common.cancel')}</button>
            <button
                    type="button"
                    class="fp-btn fp-btn-primary"
                    disabled={selected.length === 0 || busy}
                    onclick={() => onConfirm(selected)}
            >{confirmLabel}</button>
        </div>
    </div>
</div>

<style>
    .fp-backdrop {
        position: fixed;
        inset: 0;
        z-index: 10000;
        background: rgba(0, 0, 0, 0.65);
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 16px;
    }

    .fp-box {
        width: 440px;
        max-width: 100%;
        max-height: min(560px, calc(100vh - 32px));
        display: flex;
        flex-direction: column;
        background: #1b1f27;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 8px;
        box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
        overflow: hidden;
    }

    .fp-header {
        padding: 18px 20px 10px;
    }

    .fp-header h3 {
        margin: 0;
        color: #ffffff;
        font-size: 1.05rem;
        font-weight: 600;
    }

    .fp-header p {
        margin: 4px 0 0;
        color: #8f98a0;
        font-size: 0.82rem;
    }

    .fp-search {
        position: relative;
        margin: 0 20px 10px;
    }

    .fp-search-icon {
        position: absolute;
        left: 12px;
        top: 50%;
        width: 16px;
        height: 16px;
        transform: translateY(-50%);
        color: #66c0f4;
        pointer-events: none;
    }

    .fp-search input {
        width: 100%;
        box-sizing: border-box;
        padding: 10px 12px 10px 36px;
        background: #12151b;
        border: 1px solid rgba(255, 255, 255, 0.1);
        border-radius: 6px;
        color: #ffffff;
        font-size: 0.9rem;
        outline: none;
    }

    .fp-search input:focus {
        border-color: #66c0f4;
    }

    .fp-chips {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
        padding: 0 20px 10px;
    }

    .fp-chip {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        padding: 3px 8px 3px 3px;
        background: rgba(102, 192, 244, 0.15);
        border: 1px solid rgba(102, 192, 244, 0.35);
        border-radius: 999px;
        color: #c7e6fa;
        font-size: 0.8rem;
        cursor: pointer;
    }

    .fp-chip:hover {
        background: rgba(102, 192, 244, 0.25);
    }

    .fp-list {
        flex: 1;
        min-height: 120px;
        overflow-y: auto;
        padding: 0 12px;
    }

    .fp-row {
        width: 100%;
        display: flex;
        align-items: center;
        gap: 12px;
        padding: 8px;
        margin: 0;
        background: transparent;
        border: 1px solid transparent;
        border-radius: 6px;
        color: #dfe3e6;
        text-align: left;
        cursor: pointer;
    }

    .fp-row:hover {
        background: rgba(255, 255, 255, 0.05);
    }

    .fp-row.selected {
        background: rgba(102, 192, 244, 0.12);
        border-color: rgba(102, 192, 244, 0.3);
    }

    .fp-name {
        flex: 1;
        font-size: 0.92rem;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .fp-check {
        width: 20px;
        height: 20px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        border-radius: 50%;
        border: 1px solid rgba(255, 255, 255, 0.2);
        color: #ffffff;
    }

    .fp-row.selected .fp-check {
        background: #66c0f4;
        border-color: #66c0f4;
        color: #0e141b;
    }

    .fp-empty {
        padding: 24px 8px;
        text-align: center;
        color: #8f98a0;
        font-size: 0.88rem;
    }

    .fp-actions {
        display: flex;
        align-items: center;
        gap: 8px;
        padding: 14px 20px;
        border-top: 1px solid rgba(255, 255, 255, 0.06);
    }

    .fp-count {
        flex: 1;
        color: #8f98a0;
        font-size: 0.82rem;
    }

    .fp-btn {
        padding: 8px 16px;
        margin: 0;
        background: rgba(255, 255, 255, 0.08);
        border: none;
        border-radius: 4px;
        color: #dfe3e6;
        font-size: 0.88rem;
        cursor: pointer;
    }

    .fp-btn:hover:not(:disabled) {
        background: rgba(255, 255, 255, 0.14);
    }

    .fp-btn-primary {
        background: #66c0f4;
        color: #0e141b;
        font-weight: 600;
    }

    .fp-btn-primary:hover:not(:disabled) {
        background: #8dd0f7;
    }

    .fp-btn:disabled {
        opacity: 0.45;
        cursor: default;
    }
</style>
