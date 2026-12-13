<script lang="ts">
    import UserCardView from '#lib/components/UserCardView.svelte';
    import { userCardRequest, cancelUserCardHide, scheduleUserCardHide } from '#lib/userCard.ts';
    import { fetchUserCard, type UserCard } from '#lib/users.ts';

    /**
     * Renders the hover user card requested by `use:userCard`, one instance per window, in the root layout
     */

    const CARD_WIDTH = 300;
    const CARD_HEIGHT = 106;
    const GAP = 8;

    let card = $state<UserCard | null>(null);
    let position = $state({ left: 0, top: 0 });
    let loadSeq = 0;

    $effect(() => {
        const request = $userCardRequest;
        if (!request) {
            card = null;
            return;
        }
        const seq = ++loadSeq;
        const anchor = request.anchor;
        fetchUserCard(request.userId)
            .then((loaded) => {
                if (seq !== loadSeq) return;
                // Below the name, or above it when there is no room, always inside the window
                const below = anchor.bottom + GAP + CARD_HEIGHT <= window.innerHeight;
                const top = below ? anchor.bottom + GAP : Math.max(GAP, anchor.top - GAP - CARD_HEIGHT);
                const left = Math.min(Math.max(GAP, anchor.left), window.innerWidth - CARD_WIDTH - GAP);
                position = { left, top };
                card = loaded;
            })
            .catch((e) => console.warn('User card not available:', e));
    });
</script>

{#if card}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
            class="uhc"
            style="left: {position.left}px; top: {position.top}px;"
            onmouseenter={cancelUserCardHide}
            onmouseleave={scheduleUserCardHide}
    >
        <UserCardView
                userId={card.id}
                name={card.name}
                online={card.online}
                playingGameTitle={card.playingGameTitle}
                background={card.cardBackground}
        />
    </div>
{/if}

<style>
    .uhc {
        position: fixed;
        z-index: 10001;
        animation: uhc-in 0.12s ease-out;
    }

    @keyframes uhc-in {
        from { opacity: 0; transform: translateY(4px); }
        to { opacity: 1; transform: none; }
    }
</style>
