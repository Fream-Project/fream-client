<script lang="ts">
    import { can } from '#lib/stores/permissionStore.ts';
    import { t } from 'svelte-i18n';
    import { onMount, onDestroy } from 'svelte';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import { userSummaries, resolveUsers } from '#lib/users.ts';
    import { searchUsers, sendFriendRequest, handleFriendRequest } from '#lib/api.ts';

    /**
     * Search all users by name and send friend requests, or accept a pending one. `onOpenProfile` makes the
     * names clickable, main window, without it the modal only manages requests, chat window
     */
    let {
        selfId,
        friendIds,
        incomingIds,
        outgoingIds,
        onClose,
        onChanged = undefined,
        onOpenProfile = undefined
    }: {
        selfId: string;
        friendIds: string[];
        incomingIds: string[];
        outgoingIds: string[];
        onClose: () => void;
        onChanged?: () => void;
        onOpenProfile?: (id: string) => void;
    } = $props();

    const MIN_QUERY = 2;

    let query = $state('');
    let results = $state<string[]>([]);
    let searching = $state(false);
    let busyIds = $state<string[]>([]);
    let sentIds = $state<string[]>([]);
    let acceptedIds = $state<string[]>([]);
    let searchInput: HTMLInputElement | undefined = $state();
    let debounce: ReturnType<typeof setTimeout> | undefined;
    let searchSeq = 0;

    onMount(() => searchInput?.focus());
    onDestroy(() => clearTimeout(debounce));

    /**
     * Searches after typing
     */
    function onInput() {
        clearTimeout(debounce);
        debounce = setTimeout(runSearch, 250);
    }

    /**
     * Searches users
     */
    async function runSearch() {
        const q = query.trim();
        const seq = ++searchSeq;
        if (q.length < MIN_QUERY) {
            results = [];
            searching = false;
            return;
        }
        searching = true;
        try {
            const ids = (await searchUsers(q)).filter((id) => id !== selfId);
            await resolveUsers(ids);
            if (seq === searchSeq) results = ids;
        } catch (e) {
            console.error('User search failed:', e);
        } finally {
            if (seq === searchSeq) searching = false;
        }
    }

    type Relation = 'friend' | 'incoming' | 'outgoing' | 'none';

    /**
     * Relation to a user
     * @param id: string user id
     * @return Relation Relation
     */
    function relation(id: string): Relation {
        if (friendIds.includes(id) || acceptedIds.includes(id)) return 'friend';
        if (outgoingIds.includes(id) || sentIds.includes(id)) return 'outgoing';
        if (incomingIds.includes(id)) return 'incoming';
        return 'none';
    }

    /**
     * Sends, accepts or removes a request
     * @param id: string user id
     * @param rel: Relation current relation
     */
    async function act(id: string, rel: Relation) {
        busyIds = [...busyIds, id];
        try {
            if (rel === 'incoming') {
                await handleFriendRequest(id, 'accept');
                acceptedIds = [...acceptedIds, id];
            } else {
                await sendFriendRequest(id);
                sentIds = [...sentIds, id];
            }
            onChanged?.();
        } catch (e) {
            console.error('Friend request failed:', e);
        } finally {
            busyIds = busyIds.filter((b) => b !== id);
        }
    }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="us-backdrop" onclick={onClose}>
    <div class="us-box" onclick={(e) => e.stopPropagation()} role="dialog" tabindex="-1" aria-modal="true" aria-label={$t('user_search.title')}>
        <div class="us-search">
            <svg class="us-search-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                <circle cx="11" cy="11" r="7"/>
                <path d="M20 20l-3.5-3.5" stroke-linecap="round"/>
            </svg>
            <input
                    bind:this={searchInput}
                    type="text"
                    placeholder={$t('user_search.placeholder')}
                    bind:value={query}
                    oninput={onInput}
                    onkeydown={(e) => e.key === 'Escape' && onClose()}
            />
            <button type="button" class="us-close" onclick={onClose} title={$t('common.close')} aria-label={$t('common.close')}>
                <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
                    <path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>
                </svg>
            </button>
        </div>

        <div class="us-results">
            {#if query.trim().length < MIN_QUERY}
                <div class="us-hint">{$t('user_search.hint', { values: { count: MIN_QUERY } })}</div>
            {:else if searching && results.length === 0}
                <div class="us-hint">{$t('user_search.searching')}</div>
            {:else if results.length === 0}
                <div class="us-hint">{$t('user_search.no_results')}</div>
            {:else}
                {#each results as id (id)}
                    {@const rel = relation(id)}
                    {@const name = $userSummaries[id]?.name ?? ''}
                    <div class="us-row">
                        <UserAvatar userId={id} size={36} />
                        {#if onOpenProfile}
                            <button type="button" class="us-name us-name-link" onclick={() => onOpenProfile?.(id)}>{name}</button>
                        {:else}
                            <span class="us-name">{name}</span>
                        {/if}
                        {#if rel === 'friend'}
                            <span class="us-state">{$t('user_search.is_friend')}</span>
                        {:else if rel === 'outgoing'}
                            <span class="us-state">{$t('user_search.request_pending')}</span>
                        {:else}
                            <button
                                    type="button"
                                    class="us-action"
                                    disabled={busyIds.includes(id) || !$can('friends.use')}
                                    title={$can('friends.use') ? '' : $t('common.no_permission')}
                                    onclick={() => act(id, rel)}
                            >
                                {rel === 'incoming' ? $t('user_search.accept_request') : $t('user_search.send_request')}
                            </button>
                        {/if}
                    </div>
                {/each}
            {/if}
        </div>
    </div>
</div>

<style>
    .us-backdrop {
        position: fixed;
        inset: 0;
        z-index: 10000;
        background: rgba(0, 0, 0, 0.65);
        display: flex;
        align-items: flex-start;
        justify-content: center;
        padding: 12vh 16px 16px;
    }

    .us-box {
        width: 520px;
        max-width: 100%;
        max-height: 70vh;
        display: flex;
        flex-direction: column;
        background: #1b1f27;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 8px;
        box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
        overflow: hidden;
    }

    .us-search {
        position: relative;
        display: flex;
        align-items: center;
        border-bottom: 1px solid rgba(255, 255, 255, 0.06);
    }

    .us-search-icon {
        position: absolute;
        left: 16px;
        width: 18px;
        height: 18px;
        color: #66c0f4;
        pointer-events: none;
    }

    .us-search input {
        flex: 1;
        padding: 16px 12px 16px 46px;
        background: transparent;
        border: none;
        color: #ffffff;
        font-size: 1rem;
        outline: none;
    }

    .us-close {
        margin: 0 10px 0 0;
        padding: 8px;
        background: transparent;
        border: none;
        border-radius: 4px;
        color: #8f98a0;
        cursor: pointer;
        display: inline-flex;
    }

    .us-close:hover {
        background: rgba(255, 255, 255, 0.08);
        color: #ffffff;
    }

    .us-results {
        overflow-y: auto;
        padding: 8px;
    }

    .us-hint {
        padding: 22px 8px;
        text-align: center;
        color: #8f98a0;
        font-size: 0.88rem;
    }

    .us-row {
        display: flex;
        align-items: center;
        gap: 12px;
        padding: 8px;
        border-radius: 6px;
    }

    .us-row:hover {
        background: rgba(255, 255, 255, 0.04);
    }

    .us-name {
        flex: 1;
        min-width: 0;
        color: #dfe3e6;
        font-size: 0.95rem;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        text-align: left;
    }

    .us-name-link {
        margin: 0;
        padding: 0;
        background: none;
        border: none;
        cursor: pointer;
    }

    .us-name-link:hover {
        color: #66c0f4;
    }

    .us-state {
        color: #8f98a0;
        font-size: 0.8rem;
    }

    .us-action {
        margin: 0;
        padding: 6px 12px;
        background: #66c0f4;
        border: none;
        border-radius: 4px;
        color: #0e141b;
        font-size: 0.8rem;
        font-weight: 600;
        cursor: pointer;
    }

    .us-action:hover:not(:disabled) {
        background: #8dd0f7;
    }

    .us-action:disabled {
        opacity: 0.5;
        cursor: default;
    }
</style>
