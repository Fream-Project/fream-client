<script lang="ts">
    export let imageUrl: string | null = null;
    export let onClose: () => void = () => {};

    /**
     * Closes on Escape
     * @param e: KeyboardEvent event
     */
    function handleKeydown(e: KeyboardEvent) {
        if (e.key === 'Escape') onClose();
    }
</script>

<svelte:window on:keydown={handleKeydown} />

{#if imageUrl}
    <div
            class="image-modal-overlay"
            on:click={onClose}
            on:keypress={onClose}
            role="button"
            tabindex="0"
    >
        <div class="image-modal-container" on:click|stopPropagation role="none">
            <img src={imageUrl} alt="Enlarged media" class="image-modal-img" />
            <button class="image-modal-close-btn" on:click={onClose} aria-label="Close">
                ✕
            </button>
        </div>
    </div>
{/if}

<style>
    .image-modal-overlay {
        position: fixed;
        inset: 0;
        width: 100vw;
        height: 100vh;
        background: rgba(0, 0, 0, 0.88);
        backdrop-filter: blur(4px);
        display: flex;
        justify-content: center;
        align-items: center;
        z-index: 99999;
        cursor: pointer;
    }

    .image-modal-container {
        position: relative;
        max-width: 92vw;
        max-height: 92vh;
        display: flex;
        align-items: center;
        justify-content: center;
    }

    .image-modal-img {
        max-width: 100%;
        max-height: 90vh;
        border-radius: 6px;
        box-shadow: 0 8px 32px rgba(0, 0, 0, 0.7);
        object-fit: contain;
        user-select: none;
    }

    .image-modal-close-btn {
        position: absolute;
        top: -15px;
        right: -15px;
        background: #2a3f5a;
        color: #ffffff;
        border: 1px solid rgba(255, 255, 255, 0.2);
        border-radius: 50%;
        width: 36px;
        height: 36px;
        font-size: 1.1rem;
        cursor: pointer;
        display: flex;
        align-items: center;
        justify-content: center;
        transition: background 0.15s, transform 0.15s;
        box-shadow: 0 4px 12px rgba(0, 0, 0, 0.5);
    }

    .image-modal-close-btn:hover {
        background: #3d5a80;
        transform: scale(1.08);
    }
</style>