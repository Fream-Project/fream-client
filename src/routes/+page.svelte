<script lang="ts">
    import { onMount } from 'svelte';
    import { goto } from '$app/navigation';
    import { getAuthToken } from '#lib/api.ts';

    onMount(() => {
        // Replaces the start page, B on the catalog does not come back here. The layout has checked the session
        // before this page renders and removed a refused token, without one the login page follows
        goto(getAuthToken() ? '/screens/catalog' : '/screens/authentication', { replace: true });
    });
</script>

<div class="loading-state">
    <div class="spinner"></div>
</div>
