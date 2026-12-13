<script lang="ts">
    import { userSummaries, resolveUser } from '#lib/users.ts';

    /**
     * Profile picture of a user, or the first letter of the name when they have none, or it fails to load, with
     * the user's frame drawn around it. `name` overrides the cached name for the letter / alt text
     */
    let {
        userId,
        size = 32,
        name = undefined,
        rounded = true,
        showFrame = true
    }: { userId: string; size?: number; name?: string; rounded?: boolean; showFrame?: boolean } = $props();

    /**
     * The frame is this much larger than the picture, frames have a transparent middle the picture shows through
     */
    const FRAME_SCALE = 1.22;

    let failedUrl = $state<string | null>(null);
    let failedFrame = $state<string | null>(null);

    $effect(() => {
        if (userId) void resolveUser(userId);
    });

    const summary = $derived($userSummaries[userId]);
    const label = $derived(name ?? summary?.name ?? '');
    const url = $derived(summary?.avatarUrl && summary.avatarUrl !== failedUrl ? summary.avatarUrl : null);
    const frameUrl = $derived(
        showFrame && summary?.frameUrl && summary.frameUrl !== failedFrame ? summary.frameUrl : null
    );
    // Frames are square: a round picture inside would leave gaps in the corners
    const round = $derived(rounded && !frameUrl);
</script>

<span class="ua-wrap" style="width: {size}px; height: {size}px;">
    {#if url}
        <img
                class="ua-avatar"
                class:rounded={round}
                src={url}
                alt={label}
                style="width: {size}px; height: {size}px;"
                onerror={() => (failedUrl = url)}
        />
    {:else}
        <span
                class="ua-avatar ua-letter"
                class:rounded={round}
                style="width: {size}px; height: {size}px; font-size: {Math.round(size * 0.45)}px;"
                aria-label={label}
        >{label.charAt(0).toUpperCase()}</span>
    {/if}
    {#if frameUrl}
        <img
                class="ua-frame"
                src={frameUrl}
                alt=""
                aria-hidden="true"
                style="width: {size * FRAME_SCALE}px; height: {size * FRAME_SCALE}px;"
                onerror={() => (failedFrame = frameUrl)}
        />
    {/if}
</span>

<style>
    .ua-wrap {
        position: relative;
        display: inline-flex;
        flex-shrink: 0;
        align-items: center;
        justify-content: center;
    }

    .ua-avatar {
        flex-shrink: 0;
        display: inline-block;
        object-fit: cover;
        border-radius: 4px;
        background: #2a475e;
    }

    .ua-avatar.rounded {
        border-radius: 50%;
    }

    .ua-letter {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        color: #c7d5e0;
        font-weight: 700;
        user-select: none;
    }

    .ua-frame {
        position: absolute;
        left: 50%;
        top: 50%;
        transform: translate(-50%, -50%);
        pointer-events: none;
        object-fit: contain;
    }
</style>
