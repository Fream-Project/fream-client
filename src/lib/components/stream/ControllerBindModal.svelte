<script lang="ts">
    import { createEventDispatcher, onMount, onDestroy } from 'svelte';
    import '#lib/styles/multiplayer.css';
    import { t } from 'svelte-i18n';
    import { suspendPadNav } from '#lib/padNav.ts';
    import {
        controllerProfile,
        saveControllerProfile,
        createKeyboardMouseBindings,
        createEmptyBindings,
        FREAM_CONTROL_GROUPS,
        formatBindingSource,
        evaluateControlBinding,
        type FreamControlId,
        type InputBindingSource
    } from '#lib/stream/streamClient.ts';
    import {
        padConfig,
        savePadConfig,
        nativePadsSnapshot,
        formatNativeSource,
        KBM_SLOT,
        type NativePadSnapshot,
        type NativeSource
    } from '#lib/stream/padConfig.ts';

    /**
     * Viewer in a call: the player each local slot, = pad id is on the streamer's side, 0-based, the streamer itself
     * is Player 1, `null` everywhere else, where slot N simply is Player N+1
     */
    export let hostPlayers: Record<number, number> | null = null;

    const dispatch = createEventDispatcher();

    /**
     * Label of local slot `i`: the player it is, in a call: on the streamer's side, once assigned
     * @param i: number
     * @param players: Record<number, number> | null
     * @return string
     */
    function slotLabel(i: number, players: Record<number, number> | null): string {
        if (players === null) return $t('stream_input.player', { values: { n: i + 1 } });
        const hostPlayer = players[i];
        return hostPlayer != null
            ? $t('stream_input.player', { values: { n: hostPlayer + 1 } })
            : $t('multiplayer.pad_label', { values: { n: i + 1 } });
    }
    const ALL_CONTROLS: FreamControlId[] = FREAM_CONTROL_GROUPS.flatMap((g) => g.items.map((i) => i.id));

    /**
     * Controllers on this device, read natively in Rust, refreshed while the window is open
     */
    let pads: NativePadSnapshot[] = [];
    /**
     * Whose bindings are edited: a controller id or KBM_SLOT
     */
    let editTarget: string = KBM_SLOT;
    let editTargetChosen = false;

    let listeningControl: FreamControlId | null = null;
    let listenBaselinePressed = new Set<number>();
    let listenBaselineAxes = new Map<number, number>();
    let pollTimer: ReturnType<typeof setInterval> | null = null;
    let previewHeldKeys = new Set<string>();
    let kbmPreview: Record<string, number> = {};

    $: editPad = pads.find((p) => p.id === editTarget) ?? null;
    $: isKbm = editTarget === KBM_SLOT;
    $: nativeBindings = (!isKbm && $padConfig.bindings[editTarget]) || {};
    $: livePreviewState = (isKbm ? kbmPreview : (editPad?.controls ?? {})) as Record<FreamControlId, number>;
    /**
     * Controllers that have a fixed player or custom bindings but are not connected right now
     */
    $: knownOffline = Array.from(new Set([...$padConfig.slots, ...Object.keys($padConfig.bindings)]))
        .filter((id) => id && id !== KBM_SLOT && !pads.some((p) => p.id === id));
    $: highestAutoPlayer = Math.max(-1, ...pads.map((p) => p.player ?? -1));
    $: playerRows = Math.max($padConfig.slots.length, highestAutoPlayer + 1, 1);

    /**
     * Name of a pad
     * @param id: string pad id
     * @return string Name
     */
    function padName(id: string): string {
        return pads.find((p) => p.id === id)?.name ?? id.split('#')[0];
    }

    /**
     * Reads the pads and captures input
     */
    async function poll() {
        pads = await nativePadsSnapshot();
        if (!editTargetChosen && pads.length > 0) {
            editTarget = (pads.find((p) => p.active) ?? pads[0]).id;
            editTargetChosen = true;
        }
        if (listeningControl && !isKbm && editPad) captureNative(editPad);
        if (isKbm) {
            const prof = $controllerProfile;
            const next: Record<string, number> = {};
            for (const id of ALL_CONTROLS) next[id] = evaluateControlBinding(prof.bindings[id], null, previewHeldKeys, 0, 0, 0, 0, prof);
            kbmPreview = next;
        }
    }

    onMount(() => {
        void poll();
        pollTimer = setInterval(poll, 30);
    });

    onDestroy(() => {
        if (pollTimer) clearInterval(pollTimer);
        resumePadNav?.();
    });

    // While waiting for the button to bind, the controller must not also move the focus / click
    let resumePadNav: (() => void) | null = null;
    $: if (listeningControl && !resumePadNav) {
        resumePadNav = suspendPadNav();
    } else if (!listeningControl && resumePadNav) {
        resumePadNav();
        resumePadNav = null;
    }

    /**
     * Saves and closes
     */
    function close() {
        listeningControl = null;
        saveControllerProfile($controllerProfile);
        dispatch('close');
    }

    /**
     * Puts a pad on a player slot
     * @param index: number slot
     * @param value: string pad id
     */
    function setSlot(index: number, value: string) {
        const slots = [...$padConfig.slots];
        while (slots.length <= index) slots.push('');
        // A controller / the keyboard can only be one player
        if (value) for (let i = 0; i < slots.length; i++) if (slots[i] === value) slots[i] = '';
        slots[index] = value;
        savePadConfig({ ...$padConfig, slots });
    }

    /**
     * Visible player rows: never fewer than the assigned / currently used players
     */
    let visibleRows = 1;
    $: if (visibleRows < playerRows) visibleRows = playerRows;

    /**
     * Adds a player slot
     */
    function addPlayer() {
        visibleRows += 1;
    }

    /**
     * Removes the last slot
     */
    function removeLastPlayer() {
        if (visibleRows <= 1) return;
        const last = visibleRows - 1;
        if ($padConfig.slots.length > last) {
            savePadConfig({ ...$padConfig, slots: $padConfig.slots.slice(0, last) });
        }
        visibleRows = Math.max(1, last);
    }

    /**
     * Turns a pad on or off
     * @param id: string pad id
     * @param enabled: boolean on
     */
    function toggleEnabled(id: string, enabled: boolean) {
        const rest = $padConfig.disabled.filter((d) => d !== id);
        savePadConfig({ ...$padConfig, disabled: enabled ? rest : [...rest, id] });
    }

    /**
     * Picks the pad to edit
     * @param id: string pad id or kbm
     */
    function chooseEditTarget(id: string) {
        editTarget = id;
        editTargetChosen = true;
        listeningControl = null;
    }

    /**
     * Waits for input for a control
     * @param controlId: FreamControlId control
     */
    function startListening(controlId: FreamControlId) {
        listeningControl = controlId;
        listenBaselinePressed = new Set(editPad?.pressed ?? []);
        listenBaselineAxes = new Map((editPad?.axes ?? []).map((a) => [a.code, a.value]));
    }

    /**
     * Binds the input of a pad
     * @param pad: NativePadSnapshot pad
     */
    function captureNative(pad: NativePadSnapshot) {
        if (!listeningControl) return;
        const newBtn = pad.pressed.find((c) => !listenBaselinePressed.has(c));
        if (newBtn !== undefined) { assignNative(listeningControl, { kind: 'button', code: newBtn }); return; }
        for (const a of pad.axes) {
            const base = listenBaselineAxes.get(a.code) ?? 0;
            if (Math.abs(a.value - base) >= 0.5 && Math.abs(a.value) >= 0.5) {
                assignNative(listeningControl, { kind: 'axis', code: a.code, dir: a.value - base > 0 ? 1 : -1 });
                return;
            }
        }
    }

    /**
     * `undefined` = back to the standard layout, `null` = unbound
     * @param controlId: FreamControlId
     * @param source: NativeSource | null | undefined
     */
    function assignNative(controlId: FreamControlId, source: NativeSource | null | undefined) {
        const all = { ...$padConfig.bindings };
        const mine = { ...(all[editTarget] ?? {}) };
        if (source === undefined) delete mine[controlId];
        else mine[controlId] = source;
        if (Object.keys(mine).length === 0) delete all[editTarget];
        else all[editTarget] = mine;
        savePadConfig({ ...$padConfig, bindings: all });
        listeningControl = null;
    }

    /**
     * Resets the bindings of a pad
     * @param empty: boolean clear instead of default
     */
    function resetNative(empty: boolean) {
        const all = { ...$padConfig.bindings };
        if (empty) all[editTarget] = Object.fromEntries(ALL_CONTROLS.map((c) => [c, null]));
        else delete all[editTarget];
        savePadConfig({ ...$padConfig, bindings: all });
        listeningControl = null;
    }

    /**
     * Binds a key or mouse input
     * @param controlId: FreamControlId control
     * @param source: InputBindingSource | null input
     */
    function assignKbm(controlId: FreamControlId, source: InputBindingSource | null) {
        controllerProfile.update((p) => { p.bindings[controlId] = source; return p; });
        listeningControl = null;
        saveControllerProfile($controllerProfile);
    }

    /**
     * Applies a keyboard preset
     * @param preset: 'wasd' | 'empty' preset
     */
    function applyKbmPreset(preset: 'wasd' | 'empty') {
        listeningControl = null;
        controllerProfile.update((p) => {
            p.bindings = preset === 'wasd' ? createKeyboardMouseBindings() : createEmptyBindings();
            return p;
        });
        saveControllerProfile($controllerProfile);
    }

    /**
     * Binds the mouse to a stick
     * @param stick: 'left' | 'right' stick
     */
    function bindMouseToStick(stick: 'left' | 'right') {
        const pfx = stick === 'left' ? 'ls' : 'rs';
        controllerProfile.update((p) => {
            p.bindings[`${pfx}Left` as FreamControlId] = { kind: 'mouse_move', axis: 'x', dir: -1 };
            p.bindings[`${pfx}Right` as FreamControlId] = { kind: 'mouse_move', axis: 'x', dir: 1 };
            p.bindings[`${pfx}Up` as FreamControlId] = { kind: 'mouse_move', axis: 'y', dir: -1 };
            p.bindings[`${pfx}Down` as FreamControlId] = { kind: 'mouse_move', axis: 'y', dir: 1 };
            return p;
        });
        listeningControl = null;
        saveControllerProfile($controllerProfile);
    }

    /**
     * Binds a key or cancels
     * @param e: KeyboardEvent event
     */
    function handleKeyDown(e: KeyboardEvent) {
        if (listeningControl) {
            e.preventDefault();
            e.stopPropagation();
            if (e.code === 'Escape') { listeningControl = null; return; }
            if (isKbm) assignKbm(listeningControl, { kind: 'key', code: e.code });
            return;
        }
        previewHeldKeys.add(e.code);
    }

    /**
     * Releases a key
     * @param e: KeyboardEvent event
     */
    function handleKeyUp(e: KeyboardEvent) {
        previewHeldKeys.delete(e.code);
    }

    /**
     * Binds a mouse button
     * @param e: MouseEvent event
     */
    function handleCaptureMouse(e: MouseEvent) {
        if (!listeningControl || !isKbm) return;
        if (e.type === 'mousedown') assignKbm(listeningControl, { kind: 'mouse_button', button: e.button });
        else if (e.type === 'mousemove' && (Math.abs(e.movementX) >= 18 || Math.abs(e.movementY) >= 18)) {
            const axis = Math.abs(e.movementX) > Math.abs(e.movementY) ? 'x' : 'y';
            const dir = axis === 'x' ? (e.movementX > 0 ? 1 : -1) : (e.movementY > 0 ? 1 : -1);
            assignKbm(listeningControl, { kind: 'mouse_move', axis, dir });
        }
    }

    /**
     * Binds the wheel
     * @param e: WheelEvent event
     */
    function handleCaptureWheel(e: WheelEvent) {
        if (listeningControl && isKbm && e.deltaY !== 0) assignKbm(listeningControl, { kind: 'mouse_wheel', dir: e.deltaY < 0 ? 1 : -1 });
    }

    /**
     * Removes the binding of the control
     */
    function clearCurrent() {
        if (!listeningControl) return;
        if (isKbm) assignKbm(listeningControl, null);
        else assignNative(listeningControl, null);
    }
</script>

<svelte:window on:keydown={handleKeyDown} on:keyup={handleKeyUp} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<!-- svelte-ignore a11y_click_events_have_key_events -->
<div class="mp-modal-backdrop" on:click={close}>
    <div class="mp-modal-box mp-controller-bind-modal" on:click|stopPropagation style="max-height: 90vh; overflow-y: auto; max-width: 95vw;">
        <div class="mp-controller-modal-header">
            <div>
                <h3 style="margin: 0;">{$t('multiplayer.controller.title')}</h3>
                <div class="mp-controller-modal-sub">{$t('controller_config.sub')}</div>
            </div>
            <div class="mp-controller-preset-bar">
                <button type="button" class="mp-btn-primary" on:click={close}>{$t('multiplayer.controller.done')}</button>
            </div>
        </div>

        <div class="cc-sections">
            <section class="cc-section">
                <h4>{$t('controller_config.players')}</h4>
                {#each Array(visibleRows) as _, i}
                    {@const current = pads.find((p) => p.player === i)}
                    <div class="cc-row">
                        <span class="cc-player">{slotLabel(i, hostPlayers)}</span>
                        <select class="mp-select cc-select" value={$padConfig.slots[i] ?? ''} on:change={(e) => setSlot(i, e.currentTarget.value)}>
                            <option value="">{$t('controller_config.slot_auto')}</option>
                            <option value={KBM_SLOT}>{$t('controller_config.keyboard_mouse')}</option>
                            {#each pads as p (p.id)}
                                <option value={p.id}>{p.name}</option>
                            {/each}
                            {#each knownOffline as id (id)}
                                <option value={id}>{padName(id)} ({$t('controller_config.offline')})</option>
                            {/each}
                        </select>
                        <span class="cc-now">
                            {#if ($padConfig.slots[i] ?? '') === KBM_SLOT}{$t('controller_config.keyboard_mouse')}
                            {:else if current}{current.name}
                            {:else}–{/if}
                        </span>
                    </div>
                {/each}
                <div class="cc-actions">
                    <button type="button" class="mp-btn-voice-toggle" on:click={addPlayer}>+ {$t('controller_config.add_player')}</button>
                    {#if visibleRows > 1}
                        <button type="button" class="mp-btn-voice-toggle" on:click={removeLastPlayer}>− {$t('controller_config.remove_player')}</button>
                    {/if}
                </div>
                <p class="cc-hint">{$t('controller_config.players_hint')}</p>
                {#if hostPlayers !== null}
                    <p class="cc-hint">{$t('controller_config.call_players_hint')}</p>
                {/if}
            </section>

            <section class="cc-section">
                <h4>{$t('controller_config.controllers')}</h4>
                {#if pads.length === 0}
                    <p class="cc-hint">{$t('stream_input.no_controllers')}</p>
                {/if}
                {#each pads as p (p.id)}
                    <div class="cc-row">
                        <input type="checkbox" checked={p.enabled} on:change={(e) => toggleEnabled(p.id, e.currentTarget.checked)} />
                        <span class="cc-name" title={p.id}>{p.name}</span>
                        <span class="cc-now">
                            {#if !p.enabled}{$t('stream_input.off')}
                            {:else if p.player !== null}{slotLabel(p.player, hostPlayers)}
                            {:else}{$t('stream_input.waiting')}{/if}
                        </span>
                        <button type="button" class="mp-btn-voice-toggle" class:cc-selected={editTarget === p.id} on:click={() => chooseEditTarget(p.id)}>{$t('controller_config.edit_bindings')}</button>
                    </div>
                {/each}
                <div class="cc-row">
                    <span class="cc-name">{$t('controller_config.keyboard_mouse')}</span>
                    <button type="button" class="mp-btn-voice-toggle" class:cc-selected={isKbm} on:click={() => chooseEditTarget(KBM_SLOT)}>{$t('controller_config.edit_bindings')}</button>
                </div>
            </section>
        </div>

        <div class="cc-editor-head">
            <h4>{$t('controller_config.bindings_for')}</h4>
            <select class="mp-select cc-select" value={editTarget} on:change={(e) => chooseEditTarget(e.currentTarget.value)}>
                {#each pads as p (p.id)}
                    <option value={p.id}>{p.name}</option>
                {/each}
                {#each knownOffline as id (id)}
                    <option value={id}>{padName(id)} ({$t('controller_config.offline')})</option>
                {/each}
                <option value={KBM_SLOT}>{$t('controller_config.keyboard_mouse')}</option>
            </select>
            {#if isKbm}
                <button type="button" class="mp-btn-voice-toggle" on:click={() => applyKbmPreset('wasd')}>{$t('multiplayer.controller.preset_wasd')}</button>
                <button type="button" class="mp-btn-voice-toggle" on:click={() => applyKbmPreset('empty')}>{$t('multiplayer.controller.clear_all')}</button>
            {:else}
                <button type="button" class="mp-btn-voice-toggle" on:click={() => resetNative(false)}>{$t('controller_config.preset_standard')}</button>
                <button type="button" class="mp-btn-voice-toggle" on:click={() => resetNative(true)}>{$t('multiplayer.controller.clear_all')}</button>
            {/if}
        </div>
        {#if isKbm && !$padConfig.slots.includes(KBM_SLOT)}
            <p class="cc-hint">{$t('controller_config.kbm_not_assigned')}</p>
        {/if}
        {#if !isKbm && !editPad}
            <p class="cc-hint">{$t('controller_config.offline_hint')}</p>
        {/if}

        {#if listeningControl}
            <div class="mp-bind-capture-banner" on:mousedown={handleCaptureMouse} on:mousemove={handleCaptureMouse} on:wheel={handleCaptureWheel} on:contextmenu|preventDefault>
                <div class="mp-bind-capture-title">{@html $t('multiplayer.controller.waiting_for_input')} <strong>{listeningControl.toUpperCase()}</strong> {$t('multiplayer.controller.waiting_for_input_sub')}</div>
                <div class="mp-bind-capture-hint">{isKbm ? $t('controller_config.capture_kbm') : $t('controller_config.capture_pad', { values: { name: editPad?.name ?? '' } })}</div>
                <div style="display: flex; gap: 8px; margin-top: 8px;">
                    <button type="button" class="mp-btn-danger" on:click|stopPropagation={clearCurrent}>{$t('multiplayer.controller.clear_binding')}</button>
                    <button type="button" class="mp-btn-voice-toggle" on:click|stopPropagation={() => listeningControl = null}>{$t('common.cancel')}</button>
                </div>
            </div>
        {/if}

        <div class="mp-controller-modal-grid">
            <div class="mp-controller-svg-panel">
                <svg viewBox="0 0 680 430" class="mp-pad-svg" xmlns="http://www.w3.org/2000/svg">
                    <defs>
                        <linearGradient id="xgbBody" x1="0%" y1="0%" x2="0%" y2="100%">
                            <stop offset="0%" stop-color="#262c3a" />
                            <stop offset="100%" stop-color="#171b24" />
                        </linearGradient>
                    </defs>

                    <path d="M 125 92 C 72 95, 44 150, 52 245 C 58 325, 86 392, 136 396 C 178 398, 204 345, 244 312 L 436 312 C 476 345, 502 398, 544 396 C 594 392, 622 325, 628 245 C 636 150, 608 95, 555 92 Q 340 76, 125 92 Z" fill="url(#xgbBody)" stroke="#3b4459" stroke-width="2.5" />

                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'l2'} class:pressed={livePreviewState.l2 > 0.2} on:click={() => startListening('l2')}><rect x="135" y="16" width="86" height="36" rx="10" /><text x="178" y="39">L2</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'r2'} class:pressed={livePreviewState.r2 > 0.2} on:click={() => startListening('r2')}><rect x="459" y="16" width="86" height="36" rx="10" /><text x="502" y="39">R2</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'l1'} class:pressed={livePreviewState.l1 > 0.5} on:click={() => startListening('l1')}><rect x="115" y="58" width="118" height="32" rx="12" /><text x="174" y="79">L1</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'r1'} class:pressed={livePreviewState.r1 > 0.5} on:click={() => startListening('r1')}><rect x="447" y="58" width="118" height="32" rx="12" /><text x="506" y="79">R1</text></g>

                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'back'} class:pressed={livePreviewState.back > 0.5} on:click={() => startListening('back')}><rect x="258" y="148" width="42" height="24" rx="12" /><text x="279" y="164" font-size="10">BACK</text></g>

                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'guide'} class:pressed={livePreviewState.guide > 0.5} on:click={() => startListening('guide')}>
                        <circle cx="340" cy="154" r="22" />
                        <text x="340" y="161" fill="#93c5fd" font-size="20" font-weight="900" font-family="sans-serif" text-anchor="middle">F</text>
                    </g>

                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'start'} class:pressed={livePreviewState.start > 0.5} on:click={() => startListening('start')}><rect x="380" y="148" width="42" height="24" rx="12" /><text x="401" y="164" font-size="10">START</text></g>

                    <circle cx="176" cy="176" r="54" fill="#12151e" stroke="#2e3646" stroke-width="2" />
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'lsUp'} class:pressed={livePreviewState.lsUp > 0.25} on:click={() => startListening('lsUp')}><rect x="158" y="124" width="36" height="22" rx="6" /><text x="176" y="139" font-size="10">LS^</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'lsDown'} class:pressed={livePreviewState.lsDown > 0.25} on:click={() => startListening('lsDown')}><rect x="158" y="206" width="36" height="22" rx="6" /><text x="176" y="221" font-size="10">LSv</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'lsLeft'} class:pressed={livePreviewState.lsLeft > 0.25} on:click={() => startListening('lsLeft')}><rect x="122" y="165" width="32" height="22" rx="6" /><text x="138" y="180" font-size="10">&lt;LS</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'lsRight'} class:pressed={livePreviewState.lsRight > 0.25} on:click={() => startListening('lsRight')}><rect x="198" y="165" width="32" height="22" rx="6" /><text x="214" y="180" font-size="10">LS&gt;</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'l3'} class:pressed={livePreviewState.l3 > 0.5} on:click={() => startListening('l3')}><circle cx="176" cy="176" r="20" /><text x="176" y="180" font-size="11">L3</text></g>

                    <circle cx="252" cy="256" r="44" fill="#12151e" stroke="#2e3646" stroke-width="2" />
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'dpadUp'} class:pressed={livePreviewState.dpadUp > 0.5} on:click={() => startListening('dpadUp')}><rect x="238" y="214" width="28" height="26" rx="5" /><text x="252" y="231" font-size="10">UP</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'dpadDown'} class:pressed={livePreviewState.dpadDown > 0.5} on:click={() => startListening('dpadDown')}><rect x="238" y="272" width="28" height="26" rx="5" /><text x="252" y="289" font-size="10">DN</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'dpadLeft'} class:pressed={livePreviewState.dpadLeft > 0.5} on:click={() => startListening('dpadLeft')}><rect x="210" y="243" width="28" height="26" rx="5" /><text x="224" y="260" font-size="10">LF</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'dpadRight'} class:pressed={livePreviewState.dpadRight > 0.5} on:click={() => startListening('dpadRight')}><rect x="266" y="243" width="28" height="26" rx="5" /><text x="280" y="260" font-size="10">RT</text></g>

                    <circle cx="426" cy="256" r="54" fill="#12151e" stroke="#2e3646" stroke-width="2" />
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'rsUp'} class:pressed={livePreviewState.rsUp > 0.25} on:click={() => startListening('rsUp')}><rect x="408" y="204" width="36" height="22" rx="6" /><text x="426" y="219" font-size="10">RS^</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'rsDown'} class:pressed={livePreviewState.rsDown > 0.25} on:click={() => startListening('rsDown')}><rect x="408" y="286" width="36" height="22" rx="6" /><text x="426" y="301" font-size="10">RSv</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'rsLeft'} class:pressed={livePreviewState.rsLeft > 0.25} on:click={() => startListening('rsLeft')}><rect x="372" y="245" width="32" height="22" rx="6" /><text x="388" y="260" font-size="10">&lt;RS</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'rsRight'} class:pressed={livePreviewState.rsRight > 0.25} on:click={() => startListening('rsRight')}><rect x="448" y="245" width="32" height="22" rx="6" /><text x="464" y="260" font-size="10">RS&gt;</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'r3'} class:pressed={livePreviewState.r3 > 0.5} on:click={() => startListening('r3')}><circle cx="426" cy="256" r="20" /><text x="426" y="260" font-size="11">R3</text></g>

                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'y'} class:pressed={livePreviewState.y > 0.5} on:click={() => startListening('y')}><circle cx="516" cy="134" r="20" /><text x="516" y="139" font-size="14" font-weight="700">Y</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'x'} class:pressed={livePreviewState.x > 0.5} on:click={() => startListening('x')}><circle cx="474" cy="176" r="20" /><text x="474" y="181" font-size="14" font-weight="700">X</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'b'} class:pressed={livePreviewState.b > 0.5} on:click={() => startListening('b')}><circle cx="558" cy="176" r="20" /><text x="558" y="181" font-size="14" font-weight="700">B</text></g>
                    <g class="mp-svg-hotspot" class:listening={listeningControl === 'a'} class:pressed={livePreviewState.a > 0.5} on:click={() => startListening('a')}><circle cx="516" cy="218" r="20" /><text x="516" y="223" font-size="14" font-weight="700">A</text></g>
                </svg>

                <div class="mp-controller-extra-options">
                    {#if isKbm}
                        <div style="display: flex; gap: 8px; flex-wrap: wrap;">
                            <button type="button" class="mp-btn-voice-toggle" on:click={() => bindMouseToStick('right')}>{$t('multiplayer.controller.mouse_to_right_stick')}</button>
                            <button type="button" class="mp-btn-voice-toggle" on:click={() => bindMouseToStick('left')}>{$t('multiplayer.controller.mouse_to_left_stick')}</button>
                        </div>
                        <div class="mp-setting-group" style="margin-top: 6px;">
                            <label for="mp-ctrl-mousesens">{$t('multiplayer.controller.mouse_sens')} ({Math.round($controllerProfile.mouseSensitivity * 100)}%)</label>
                            <input id="mp-ctrl-mousesens" type="range" min="0.2" max="3.0" step="0.1" bind:value={$controllerProfile.mouseSensitivity} on:change={() => saveControllerProfile($controllerProfile)} />
                        </div>
                    {:else}
                        <div class="mp-setting-group" style="margin-top: 8px;">
                            <label for="mp-ctrl-deadzone">{$t('multiplayer.controller.deadzone')} ({Math.round($padConfig.deadzone * 100)}%)</label>
                            <input id="mp-ctrl-deadzone" type="range" min="0.02" max="0.45" step="0.01" value={$padConfig.deadzone}
                                   on:change={(e) => savePadConfig({ ...$padConfig, deadzone: Number(e.currentTarget.value) })} />
                        </div>
                    {/if}
                </div>
            </div>

            <div class="mp-controller-bind-list">
                {#each FREAM_CONTROL_GROUPS as group}
                    <div class="mp-bind-group-header">{$t(group.groupTitleKey)}</div>
                    {#each group.items as item (item.id)}
                        <div class="mp-bind-row" class:listening={listeningControl === item.id} class:active-input={(livePreviewState[item.id] ?? 0) > 0.25}>
                            <span class="mp-bind-label">{$t(item.labelKey)}</span>
                            <div class="mp-bind-actions">
                                <button type="button" class="mp-bind-slot-btn" class:listening={listeningControl === item.id} on:click={() => startListening(item.id)}>
                                    {#if listeningControl === item.id}{$t('multiplayer.controller.press_input')}
                                    {:else if isKbm}{formatBindingSource($controllerProfile.bindings[item.id], $t)}
                                    {:else}{formatNativeSource(nativeBindings[item.id], $t)}{/if}
                                </button>
                                {#if isKbm && $controllerProfile.bindings[item.id]}
                                    <button type="button" class="mp-bind-clear-btn" title={$t('multiplayer.controller.remove_binding')} on:click={() => assignKbm(item.id, null)}>X</button>
                                {:else if !isKbm && nativeBindings[item.id] !== undefined}
                                    <button type="button" class="mp-bind-clear-btn" title={$t('controller_config.back_to_standard')} on:click={() => assignNative(item.id, undefined)}>↺</button>
                                {/if}
                            </div>
                        </div>
                    {/each}
                {/each}
            </div>
        </div>
    </div>
</div>

<style>
    .cc-sections { display: grid; grid-template-columns: repeat(auto-fit, minmax(300px, 1fr)); gap: 14px; margin: 10px 0 14px; }
    .cc-section { display: flex; flex-direction: column; gap: 6px; padding: 10px; border-radius: 10px; background: rgba(30, 41, 59, 0.35); }
    .cc-section h4, .cc-editor-head h4 { margin: 0 0 4px; font-size: 12px; text-transform: uppercase; letter-spacing: 0.05em; color: #94a3b8; }
    .cc-row { display: flex; align-items: center; gap: 8px; font-size: 13px; }
    .cc-row input[type='checkbox'] { width: 18px; height: 18px; accent-color: #10b981; flex-shrink: 0; }
    .cc-player { width: 72px; flex-shrink: 0; font-weight: 600; }
    .cc-select { flex: 1; min-width: 0; }
    .cc-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .cc-now { flex-shrink: 0; max-width: 40%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 11px; color: #94a3b8; }
    .cc-actions { display: flex; gap: 8px; flex-wrap: wrap; }
    .cc-hint { margin: 0; font-size: 11px; line-height: 1.4; color: #94a3b8; }
    .cc-editor-head { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; margin-bottom: 6px; }
    .cc-editor-head h4 { margin: 0; }
    .cc-editor-head .cc-select { flex: 0 1 320px; }
    :global(.cc-selected) { border-color: #10b981 !important; color: #6ee7b7 !important; }
</style>
