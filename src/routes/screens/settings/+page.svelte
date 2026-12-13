<script lang="ts">
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import PluginSettingsSection from '#lib/components/plugins/PluginSettingsSection.svelte';
    import StreamCodecSetting from '#lib/components/stream/StreamCodecSetting.svelte';
    import DeviceSettings from '#lib/components/DeviceSettings.svelte';
    import '#lib/styles/settings.css';
    import { t, locale } from 'svelte-i18n';
    import { onMount, onDestroy } from 'svelte';
    import { open } from '@tauri-apps/plugin-dialog';
    import { getActiveServer, fetchCurrentUserId } from '#lib/api.ts';
    import { initLibraryStorage } from '#lib/tauri/library.ts';
    import { STORAGE_PATH_KEY, USER_ID_KEY, reportStorageRoot } from '#lib/tauri/scope.ts';
    import StreamInputSettings from '#lib/components/stream/StreamInputSettings.svelte';
    import ControllerBindModal from '#lib/components/stream/ControllerBindModal.svelte';
    import { invoke } from '@tauri-apps/api/core';
    import {
        OVERLAY_ENABLED_KEY,
        OVERLAY_BROWSER_HOME_KEY,
        DEFAULT_BROWSER_HOME,
        OVERLAY_HOTKEY_KEY,
        DEFAULT_OVERLAY_HOTKEY,
        overlayHotkey as loadOverlayHotkey,
        hotkeyFromEvent,
        formatHotkey,
        OVERLAY_PAD_HOTKEY_KEY,
        OVERLAY_PAD_EXCLUSIVE_KEY,
        overlayPadExclusive as loadOverlayPadExclusive,
        DEFAULT_OVERLAY_PAD_HOTKEY,
        PAD_HOTKEY_BUTTONS,
        MAX_PAD_HOTKEY_BUTTONS,
        overlayPadHotkey as loadOverlayPadHotkey,
        padHotkeyFromButtons,
        formatPadHotkey
    } from '#lib/overlaySettings.ts';
    import { suspendPadNav } from '#lib/padNav.ts';
    import { nativePadsSnapshot } from '#lib/stream/padConfig.ts';
    let showControllerConfig = false;

    let isLangDropdownOpen = false;
    let storagePath = "";
    let isInitialized = false;
    let initError = "";
    let isTzDropdownOpen = false;

    // Audio State
    let notificationSound = true;
    let notificationVolume = 0.5;

    // In-game overlay
    let overlayEnabled = localStorage.getItem(OVERLAY_ENABLED_KEY) !== 'false';
    let overlayMode: 'gamescope' | 'nested' | 'unavailable' | '' = '';
    let overlayBrowserHome = localStorage.getItem(OVERLAY_BROWSER_HOME_KEY) || DEFAULT_BROWSER_HOME;

    // Overlay key: click, then press the new combination, Escape cancels
    let overlayHotkey = loadOverlayHotkey();
    let capturingHotkey = false;
    let hotkeyError = '';

    /**
     * Saves the overlay hotkey
     * @param hotkey: string hotkey
     */
    function saveOverlayHotkey(hotkey: string) {
        overlayHotkey = hotkey;
        localStorage.setItem(OVERLAY_HOTKEY_KEY, hotkey);
        void invoke('overlay_set_hotkey', { hotkey }).catch(() => {});
    }

    /**
     * Waits for a new hotkey
     */
    function startHotkeyCapture() {
        hotkeyError = '';
        capturingHotkey = true;
    }

    // Controller button: click, then press the buttons, they count once all are released again, Escape cancels
    let overlayPadHotkey = loadOverlayPadHotkey();
    let overlayPadExclusive = loadOverlayPadExclusive();
    let capturingPad = false;
    let padHotkeyError = '';
    let padPollTimer: ReturnType<typeof setInterval> | null = null;
    let resumePadNav: (() => void) | null = null;
    /**
     * Longest wait for a controller combination
     */
    const PAD_CAPTURE_TIMEOUT_MS = 15_000;

    /**
     * Saves the controller combination
     * @param hotkey: string combination
     */
    function saveOverlayPadHotkey(hotkey: string) {
        overlayPadHotkey = hotkey;
        localStorage.setItem(OVERLAY_PAD_HOTKEY_KEY, hotkey);
        void invoke('overlay_set_pad_hotkey', { hotkey }).catch(() => {});
    }

    /**
     * Switches "Controller only for the overlay"
     */
    function toggleOverlayPadExclusive() {
        overlayPadExclusive = !overlayPadExclusive;
        localStorage.setItem(OVERLAY_PAD_EXCLUSIVE_KEY, overlayPadExclusive ? 'true' : 'false');
        void invoke('overlay_set_pad_exclusive', { enabled: overlayPadExclusive }).catch(() => {});
    }

    /**
     * Waits for a new controller combination, first until the button that started it is released
     */
    function startPadCapture() {
        if (capturingPad) return;
        padHotkeyError = '';
        capturingPad = true;
        // The buttons are read here, navigation with them pauses
        resumePadNav = suspendPadNav();
        const started = Date.now();
        let released = false;
        const seen = new Set<string>();
        padPollTimer = setInterval(async () => {
            const pads = await nativePadsSnapshot();
            if (!capturingPad) return;
            const down = new Set<string>();
            for (const pad of pads.filter((p) => p.enabled)) {
                for (const [control, value] of Object.entries(pad.controls)) {
                    if (value >= 0.5) down.add(control);
                }
            }
            const buttons = PAD_HOTKEY_BUTTONS.map((b) => b.id).filter((id) => down.has(id));
            if (!released) {
                released = buttons.length === 0;
            } else if (buttons.length > 0) {
                buttons.forEach((b) => seen.add(b));
            } else if (seen.size > 0) {
                const hotkey = padHotkeyFromButtons(seen);
                stopPadCapture();
                if (hotkey) saveOverlayPadHotkey(hotkey);
                else padHotkeyError = $t('overlay.settings.pad_hotkey_too_many', { values: { max: MAX_PAD_HOTKEY_BUTTONS } });
                return;
            }
            if (Date.now() - started > PAD_CAPTURE_TIMEOUT_MS) stopPadCapture();
        }, 30);
    }

    /**
     * Stops waiting for a controller combination
     */
    function stopPadCapture() {
        if (padPollTimer) clearInterval(padPollTimer);
        padPollTimer = null;
        resumePadNav?.();
        resumePadNav = null;
        capturingPad = false;
    }

    onDestroy(stopPadCapture);

    /**
     * Takes the pressed combination, Escape also cancels the controller capture
     * @param e: KeyboardEvent event
     */
    function onHotkeyCaptureKey(e: KeyboardEvent) {
        if (capturingPad && e.code === 'Escape') {
            e.preventDefault();
            stopPadCapture();
            return;
        }
        if (!capturingHotkey) return;
        e.preventDefault();
        e.stopPropagation();
        if (e.code === 'Escape') {
            capturingHotkey = false;
            return;
        }
        const result = hotkeyFromEvent(e);
        if (result.kind === 'pending') return;
        if (result.kind === 'needs_modifier') {
            hotkeyError = $t('overlay.settings.hotkey_needs_modifier');
            return;
        }
        hotkeyError = '';
        capturingHotkey = false;
        saveOverlayHotkey(result.hotkey);
    }

    /**
     * Turns the overlay on or off
     */
    function toggleOverlay() {
        overlayEnabled = !overlayEnabled;
        localStorage.setItem(OVERLAY_ENABLED_KEY, overlayEnabled ? 'true' : 'false');
        void invoke('overlay_set_enabled', { enabled: overlayEnabled }).catch(() => {});
    }

    /**
     * Saves the browser start page
     */
    function saveOverlayBrowserHome() {
        let value = overlayBrowserHome.trim();
        if (value && !/^https?:\/\//i.test(value)) value = `https://${value}`;
        overlayBrowserHome = value || DEFAULT_BROWSER_HOME;
        if (overlayBrowserHome === DEFAULT_BROWSER_HOME) localStorage.removeItem(OVERLAY_BROWSER_HOME_KEY);
        else localStorage.setItem(OVERLAY_BROWSER_HOME_KEY, overlayBrowserHome);
    }

    $: currentTzObj = availableTimezones.find(t => t.code === currentTz);

    const availableTimezones = [
        { country_code: 'DE', code: 'Europe/Berlin', key: 'timezone.europe_berlin' },
        { country_code: 'GB', code: 'Europe/London', key: 'timezone.europe_london' },
        { country_code: 'FR', code: 'Europe/Paris', key: 'timezone.europe_paris' },
        { country_code: 'CH', code: 'Europe/Zurich', key: 'timezone.europe_zurich' },
        { country_code: 'AT', code: 'Europe/Vienna', key: 'timezone.europe_vienna' },
        { country_code: 'ES', code: 'Europe/Madrid', key: 'timezone.europe_madrid' },
        { country_code: 'IT', code: 'Europe/Rome', key: 'timezone.europe_rome' },
        { country_code: 'UA', code: 'Europe/Kyiv', key: 'timezone.europe_kyiv' },
        { country_code: 'RU', code: 'Europe/Moscow', key: 'timezone.europe_moscow' },
        { country_code: 'US', code: 'America/New_York', key: 'timezone.america_new_york' },
        { country_code: 'US', code: 'America/Chicago', key: 'timezone.america_chicago' },
        { country_code: 'US', code: 'America/Denver', key: 'timezone.america_denver' },
        { country_code: 'US', code: 'America/Los_Angeles', key: 'timezone.america_los_angeles' },
        { country_code: 'CA', code: 'America/Toronto', key: 'timezone.america_toronto' },
        { country_code: 'BR', code: 'America/Sao_Paulo', key: 'timezone.america_sao_paulo' },
        { country_code: 'JP', code: 'Asia/Tokyo', key: 'timezone.asia_tokyo' },
        { country_code: 'CN', code: 'Asia/Shanghai', key: 'timezone.asia_shanghai' },
        { country_code: 'SG', code: 'Asia/Singapore', key: 'timezone.asia_singapore' },
        { country_code: 'AE', code: 'Asia/Dubai', key: 'timezone.asia_dubai' },
        { country_code: 'IN', code: 'Asia/Kolkata', key: 'timezone.asia_kolkata' },
        { country_code: 'KR', code: 'Asia/Seoul', key: 'timezone.asia_seoul' },
        { country_code: 'AU', code: 'Australia/Sydney', key: 'timezone.australia_sydney' },
        { country_code: 'NZ', code: 'Pacific/Auckland', key: 'timezone.pacific_auckland' },
        { country_code: 'UTC', code: 'UTC', key: 'timezone.utc' }
    ];

    let currentTz = localStorage.getItem('app_timezone') || 'Europe/Berlin';

    /**
     * Changes the timezone
     * @param tz: object timezone
     */
    function changeTimezone(tz: { country_code: string, code: string, key: string }) {
        currentTz = tz.code;
        localStorage.setItem('app_timezone', tz.code);
        localStorage.setItem('country_code', tz.country_code);
        isTzDropdownOpen = false;
    }

    /**
     * Turns the sound on or off
     */
    function togglePlayNotificationSound() {
        notificationSound = !notificationSound;
        localStorage.setItem('notification_sound', notificationSound ? 'true' : 'false');
    }

    /**
     * Sets the sound volume
     * @param val: number volume
     */
    function setNotificationVolume(val: number) {
        notificationVolume = Math.max(0, Math.min(val, 1));
        localStorage.setItem('notification_volume', notificationVolume.toString());
    }

    const availableLanguages = [
        { code: 'de', flag: '🇩🇪', labelKey: 'settings.lang_de' },
        { code: 'en', flag: '🇬🇧', labelKey: 'settings.lang_en' }
    ];

    $: currentLang = availableLanguages.find(l => l.code === $locale) || availableLanguages[0];

    onMount(async () => {
        const savedSound = localStorage.getItem('notification_sound');
        notificationSound = savedSound === null ? true : savedSound === 'true';

        const savedVol = localStorage.getItem('notification_volume');
        notificationVolume = savedVol !== null ? parseFloat(savedVol) : 0.3;

        invoke<{ mode: 'gamescope' | 'nested' | 'unavailable' }>('overlay_info')
            .then((info) => (overlayMode = info.mode))
            .catch(() => (overlayMode = ''));

        const savedPath = localStorage.getItem(STORAGE_PATH_KEY);
        if (savedPath) {
            storagePath = savedPath;
            await verifyAndInitStorage(savedPath);
        }
    });

    /**
     * Changes the language
     * @param langCode: string language
     */
    function changeLanguage(langCode: string) {
        $locale = langCode;
        localStorage.setItem('app_lang', langCode);
        isLangDropdownOpen = false;
    }

    /**
     * Closes the dropdown
     */
    function closeDropdown() {
        isLangDropdownOpen = false;
        isTzDropdownOpen = false;
    }

    /**
     * Picks the storage folder
     */
    async function selectStorageFolder() {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: $t('settings.storage')
            });

            if (selected && typeof selected === 'string') {
                storagePath = selected;
                localStorage.setItem(STORAGE_PATH_KEY, selected);
                reportStorageRoot();
                await verifyAndInitStorage(selected);
            }
        } catch (err: any) {
            console.error("Failed to select folder:", err);
            initError = err?.message || err.toString();
        }
    }

    /**
     * Checks and sets up a storage folder
     * @param path: string folder
     */
    async function verifyAndInitStorage(path: string) {
        initError = "";
        isInitialized = false;

        try {
            let currentUserUuid = localStorage.getItem(USER_ID_KEY);
            if (!currentUserUuid) {
                currentUserUuid = await fetchCurrentUserId();
                localStorage.setItem(USER_ID_KEY, currentUserUuid);
            }
            await initLibraryStorage(path, getActiveServer(), currentUserUuid);
            isInitialized = true;
        } catch (err: any) {
            console.error("Storage Initialization Error:", err);
            initError = err.toString();
            isInitialized = false;
        }
    }
</script>

<style>
    .setting-hint {
        display: block;
        margin-top: 3px;
        font-size: 0.8rem;
        color: #8f98a0;
        font-weight: 400;
    }
    .overlay-home-input {
        width: 280px;
        max-width: 100%;
        box-sizing: border-box;
        padding: 7px 10px;
        background: rgba(0, 0, 0, 0.25);
        border: 1px solid rgba(255, 255, 255, 0.12);
        border-radius: 4px;
        color: #ffffff;
        font-size: 0.85rem;
        outline: none;
    }
    .overlay-home-input:focus {
        border-color: #66c0f4;
    }
    .stream-input-box {
        max-width: 520px;
        margin-top: 10px;
    }
    .hotkey-control {
        display: flex;
        gap: 8px;
        flex-wrap: wrap;
        justify-content: flex-end;
    }
    .hotkey-button {
        min-width: 160px;
        font-variant-numeric: tabular-nums;
    }
    .hotkey-button.capturing {
        border-color: #66c0f4;
        color: #66c0f4;
    }
    .hotkey-error {
        color: #f87171;
    }
</style>

<svelte:window on:click={closeDropdown} on:keydown|capture={onHotkeyCaptureKey} />

<div class="page-container">
    <PluginArea name="settings.top" />
    <div class="page-header">
        <div class="page-header-titles">
            <h2>{$t('settings.title')}</h2>
        </div>
    </div>

    <!-- UI Einstellungen -->
    <section class="info-section settings-section">
        <h2>{$t('settings.section_ui')}</h2>

        <div class="settings-list">
            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('settings.language')}:</span>
                </div>

                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div class="setting-control" on:click|stopPropagation>
                    <button
                            class="dropdown-trigger"
                            class:open={isLangDropdownOpen}
                            on:click={() => isLangDropdownOpen = !isLangDropdownOpen}
                    >
                        <span class="selected-value">
                            {currentLang.flag} {$t(currentLang.labelKey)}
                        </span>
                        <span class="arrow">▼</span>
                    </button>

                    {#if isLangDropdownOpen}
                        <div class="dropdown-menu">
                            {#each availableLanguages as lang}
                                <button
                                        class="dropdown-item"
                                        class:active={$locale === lang.code}
                                        on:click={() => changeLanguage(lang.code)}
                                >
                                    {lang.flag} {$t(lang.labelKey)}
                                </button>
                            {/each}
                        </div>
                    {/if}
                </div>
            </div>

            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('settings.timezone')}:</span>
                </div>

                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div class="setting-control" on:click|stopPropagation>
                    <button
                            class="dropdown-trigger"
                            class:open={isTzDropdownOpen}
                            on:click={() => isTzDropdownOpen = !isTzDropdownOpen}
                    >
                        <span class="selected-value">
                            {currentTzObj ? $t(currentTzObj.key) : currentTz}
                        </span>
                        <span class="arrow">▼</span>
                    </button>

                    {#if isTzDropdownOpen}
                        <div class="dropdown-menu">
                            {#each availableTimezones as tz}
                                <button
                                        class="dropdown-item"
                                        class:active={currentTz === tz.code}
                                        on:click={() => changeTimezone(tz)}
                                >
                                    {$t(tz.key)}
                                </button>
                            {/each}
                        </div>
                    {/if}
                </div>
            </div>
        </div>
    </section>

    <!-- Compatibility Tools and Executors -->
    <section class="info-section settings-section">
        <h2>{$t('settings.section_tools')}</h2>
        <div class="settings-list">
            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('settings.compat_tools')}:</span>
                    <p class="setting-hint">{$t('settings.compat_tools_hint')}</p>
                </div>
                <div class="setting-control">
                    <a href="/screens/settings/runtime" class="btn-action" style="text-decoration: none;">
                        {$t('settings.runtime_manager', { default: 'Runtime-Verwaltung' })}
                    </a>
                </div>
            </div>

            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('settings.executors_title', { default: 'Game Executors & Execution Pläne' })}:</span>
                    <p class="setting-hint">
                        {$t('settings.executors_hint', { default: 'Aktualisiere oder bearbeite lokale Execution Pläne und Startphasen' })}
                    </p>
                </div>
                <div class="setting-control">
                    <a href="/screens/settings/executors" class="btn-action" style="text-decoration: none;">
                        {$t('settings.executor_manager', { default: 'Executor-Verwaltung' })}
                    </a>
                </div>
            </div>
        </div>
    </section>

    <!-- In-Game-Overlay -->
    <section class="info-section settings-section">
        <h2>{$t('overlay.settings.title')}</h2>
        <div class="settings-list">
            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('overlay.settings.enabled')}</span>
                    <p class="setting-hint">
                        {#if overlayMode === 'unavailable'}
                            {$t('overlay.settings.unavailable')}
                        {:else if overlayMode === 'gamescope'}
                            {$t('overlay.settings.mode_gamescope')}
                        {:else}
                            {$t('overlay.settings.enabled_hint')}
                        {/if}
                    </p>
                </div>
                <div class="setting-control">
                    <label class="switch">
                        <input type="checkbox" checked={overlayEnabled} disabled={overlayMode === 'unavailable'} on:change={toggleOverlay} />
                        <span class="slider round"></span>
                    </label>
                </div>
            </div>

            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('overlay.settings.hotkey')}</span>
                    <p class="setting-hint">
                        {#if hotkeyError}
                            <span class="hotkey-error">{hotkeyError}</span>
                        {:else}
                            {$t('overlay.settings.hotkey_hint')}
                        {/if}
                    </p>
                </div>
                <div class="setting-control hotkey-control">
                    <button
                            type="button"
                            class="btn-action hotkey-button"
                            class:capturing={capturingHotkey}
                            on:click={startHotkeyCapture}
                            on:blur={() => (capturingHotkey = false)}
                    >
                        {capturingHotkey ? $t('overlay.settings.hotkey_press') : formatHotkey(overlayHotkey, $t)}
                    </button>
                    {#if overlayHotkey !== DEFAULT_OVERLAY_HOTKEY}
                        <button type="button" class="btn-action" on:click={() => saveOverlayHotkey(DEFAULT_OVERLAY_HOTKEY)}>
                            {$t('overlay.settings.hotkey_reset')}
                        </button>
                    {/if}
                </div>
            </div>

            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('overlay.settings.pad_hotkey')}</span>
                    <p class="setting-hint">
                        {#if padHotkeyError}
                            <span class="hotkey-error">{padHotkeyError}</span>
                        {:else}
                            {$t('overlay.settings.pad_hotkey_hint')}
                        {/if}
                    </p>
                </div>
                <div class="setting-control hotkey-control">
                    <button
                            type="button"
                            class="btn-action hotkey-button"
                            class:capturing={capturingPad}
                            on:click={() => (capturingPad ? stopPadCapture() : startPadCapture())}
                    >
                        {capturingPad ? $t('overlay.settings.pad_hotkey_press') : formatPadHotkey(overlayPadHotkey, $t)}
                    </button>
                    {#if overlayPadHotkey !== DEFAULT_OVERLAY_PAD_HOTKEY}
                        <button type="button" class="btn-action" on:click={() => saveOverlayPadHotkey(DEFAULT_OVERLAY_PAD_HOTKEY)}>
                            {$t('overlay.settings.hotkey_reset')}
                        </button>
                    {/if}
                </div>
            </div>

            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('overlay.settings.pad_exclusive')}</span>
                    <p class="setting-hint">{$t('overlay.settings.pad_exclusive_hint')}</p>
                </div>
                <div class="setting-control">
                    <label class="switch">
                        <input type="checkbox" checked={overlayPadExclusive} on:change={toggleOverlayPadExclusive} />
                        <span class="slider round"></span>
                    </label>
                </div>
            </div>

            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('overlay.settings.browser_home')}</span>
                    <p class="setting-hint">{$t('overlay.settings.browser_home_hint')}</p>
                </div>
                <div class="setting-control">
                    <input
                            class="overlay-home-input"
                            type="url"
                            spellcheck="false"
                            bind:value={overlayBrowserHome}
                            placeholder={DEFAULT_BROWSER_HOME}
                            on:change={saveOverlayBrowserHome}
                    />
                </div>
            </div>
        </div>
    </section>

    <!-- Audio Einstellungen -->
    <section class="info-section settings-section">
        <h2>{$t('settings.section_audio')}</h2>
        <div class="settings-list">
            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('settings.notifications')}</span>
                </div>
                <div class="setting-control">
                    <label class="switch">
                        <input type="checkbox" checked={notificationSound} on:change={togglePlayNotificationSound} />
                        <span class="slider round"></span>
                    </label>
                </div>
            </div>

            <div class="setting-row">
                <div class="setting-label">
                    <span>{$t('settings.volume')}</span>
                </div>
                <div class="setting-control volume-control-group">
                    <input
                            type="range"
                            class="volume-slider"
                            min="0"
                            max="1"
                            step="0.01"
                            value={notificationVolume}
                            on:input={(e) => setNotificationVolume(parseFloat(e.currentTarget.value))}
                    />
                    <span class="volume-percentage">{Math.round(notificationVolume * 100)}%</span>
                </div>
            </div>
        </div>
    </section>

    <!-- Remote Play & Streaming -->
    <section class="info-section settings-section">
        <h2>{$t('settings.section_streaming')}</h2>
        <p class="setting-hint">{$t('settings.stream_inputs_hint')}</p>
        <div class="stream-input-box">
            <StreamCodecSetting />
        </div>
        <div class="stream-input-box">
            <StreamInputSettings />
            <button type="button" class="btn-action" style="margin-top: 10px;" on:click={() => showControllerConfig = true}>
                {$t('multiplayer.controller.configure')}
            </button>
        </div>
    </section>
    {#if showControllerConfig}
        <ControllerBindModal on:close={() => showControllerConfig = false} />
    {/if}

    <!-- This device and the user's devices -->
    <section class="info-section settings-section">
        <h2>{$t('settings.devices.title')}</h2>
        <DeviceSettings />
    </section>

    <!-- Storage settings, the install error of a game page links here with #storage -->
    <section class="info-section settings-section" id="storage">
        <h2>{$t('settings.storage')}</h2>

        <div class="settings-list">
            <div class="setting-row path-row">
                <div class="setting-label">
                    <span>{$t('settings.library_path')}:</span>
                </div>

                <div class="path-control-group">
                    <input
                            type="text"
                            class="form-input path-input"
                            readonly
                            value={storagePath}
                            placeholder={$t('settings.storage_not_set')}
                    />
                    <button class="btn-action btn-browse" on:click={selectStorageFolder}>
                        {$t('settings.browse')}
                    </button>
                </div>
            </div>

            {#if storagePath}
                <div class="storage-status-info">
                    {#if initError}
                        <span class="status-badge error">✕ {initError}</span>
                    {:else if isInitialized}
                        <span class="status-badge success">✓ {$t('settings.storage_ready')}</span>
                    {/if}
                </div>
            {/if}
        </div>
    </section>

    <PluginSettingsSection />
</div>
