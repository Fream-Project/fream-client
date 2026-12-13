<script lang="ts">
    import { onMount, onDestroy, tick } from 'svelte';
    import { t, locale } from 'svelte-i18n';
    import { invoke } from '@tauri-apps/api/core';
    import { listen, emit, type UnlistenFn } from '@tauri-apps/api/event';
    import OverlayBrowser from '#lib/components/overlay/OverlayBrowser.svelte';
    import { fetchAllGames } from '#lib/api.ts';
    import type { OverlayPanel } from '#lib/overlaySettings.ts';
    import { activePlugins, pluginTitle } from '#lib/plugins/clientPlugins.ts';
    import {
        OVERLAY_HOTKEY_KEY,
        DEFAULT_OVERLAY_HOTKEY,
        overlayHotkey,
        formatHotkey,
        OVERLAY_PAD_HOTKEY_KEY,
        DEFAULT_OVERLAY_PAD_HOTKEY,
        overlayPadHotkey,
        formatPadHotkey
    } from '#lib/overlaySettings.ts';
    import type { GameBridgeEvent } from '#lib/api/multiplayer.ts';
    import { inviteWindowUrl } from '#lib/gameInvites.ts';
    import { uiLog } from '#lib/uiDiagnostics.ts';
    import ToastCard, { type ToastData } from '#lib/components/ToastCard.svelte';
    import OverlayHud from '#lib/components/overlay/OverlayHud.svelte';
    import OverlayHudSettings from '#lib/components/overlay/OverlayHudSettings.svelte';
    import { hudSettings, reloadHudSettings, HUD_STORAGE_KEY } from '#lib/overlayHud.ts';
    import '#lib/styles/notifications.css';
    import { FRAME_PAD_EXIT, handlePadNav, padNavFocus, setPadNavFocus, type FramePadMessage, type NavEvent } from '#lib/padNav.ts';

    /**
     * In-game overlay, Shift+Tab or the guide button by default, own process inside gamescope, see src-tauri/src/overlay
     * Transparent page over the game, windows show client pages in iframes or the web browser
     * Commands run in the client, pinned windows stay visible while closed, input then belongs to the game
     */
    interface WinState {
        panel: OverlayPanel;
        open: boolean;
        pinned: boolean;
        x: number;
        y: number;
        w: number;
        h: number;
        z: number;
        /**
         * Page shown in the window, Fream panels
         */
        src: string;
    }

    const LAYOUT_KEY = 'fream_overlay_layout_v1';
    const MIN_W = 360;
    const MIN_H = 240;
    /**
     * Height kept free at the bottom for the bar and the hint below it
     */
    const BAR_SPACE = 140;

    const PANELS: { panel: OverlayPanel; labelKey: string; src: string; bar?: false }[] = [
        { panel: 'library', labelKey: 'overlay.panel.library', src: '/screens/library' },
        { panel: 'catalog', labelKey: 'overlay.panel.catalog', src: '/screens/catalog' },
        { panel: 'downloads', labelKey: 'overlay.panel.downloads', src: '/screens/downloads' },
        { panel: 'profile', labelKey: 'overlay.panel.profile', src: '/screens/profile/me' },
        { panel: 'settings', labelKey: 'overlay.panel.settings', src: '/screens/settings' },
        { panel: 'chat', labelKey: 'overlay.panel.chat', src: '/screens/chat' },
        { panel: 'multiplayer', labelKey: 'overlay.panel.multiplayer', src: '/screens/multiplayer' },
        { panel: 'browser', labelKey: 'overlay.panel.browser', src: '' },
        { panel: 'hud', labelKey: 'overlay.panel.hud', src: '' },
        { panel: 'invite', labelKey: 'game_invite.title', src: '/screens/game-invite', bar: false }
    ];
    const BAR_PANELS = PANELS.filter((p) => p.bar !== false);

    /**
     * Overlay pages of the running plugins, windows like the Fream panels
     */
    const pluginPanels = $derived(
        $activePlugins
            .filter((p) => p.client.pages.overlay)
            .map((p) => ({
                panel: `plugin:${p.id}` as OverlayPanel,
                labelKey: '',
                label: pluginTitle(p, $locale),
                src: `/screens/plugin/${p.id}?slot=overlay`
            }))
    );

    /**
     * Shown name of a panel
     * @param panel: string panel
     * @return string Text
     */
    function panelLabel(panel: string): string {
        const plugin = pluginPanels.find((p) => p.panel === panel);
        if (plugin) return plugin.label;
        return $t(PANELS.find((p) => p.panel === panel)?.labelKey ?? '');
    }

    /**
     * Plugin windows are created when first opened, their size / position are remembered like the others
     * @param panel: OverlayPanel
     */
    function ensureWindow(panel: OverlayPanel) {
        if (windows[panel]) return;
        const entry = pluginPanels.find((p) => p.panel === panel);
        if (!entry) return;
        const base = defaultWindow(panel, Object.keys(windows).length);
        base.src = entry.src;
        let saved: Partial<WinState> = {};
        try {
            saved = JSON.parse(localStorage.getItem(LAYOUT_KEY) || '{}')[panel] ?? {};
        } catch { /* default position */ }
        windows[panel] = {
            ...base,
            x: typeof saved.x === 'number' ? saved.x : base.x,
            y: typeof saved.y === 'number' ? saved.y : base.y,
            w: typeof saved.w === 'number' ? saved.w : base.w,
            h: typeof saved.h === 'number' ? saved.h : base.h,
            pinned: !!saved.pinned
        };
    }

    /**
     * How long a notification stays, like in the client
     */
    const TOAST_MS = 5000;

    let booted = $state(false);
    let open = $state(false);
    /**
     * The overlay key, setting, shown in the close hint
     */
    let hotkey = $state(DEFAULT_OVERLAY_HOTKEY);
    let padHotkey = $state(DEFAULT_OVERLAY_PAD_HOTKEY);
    let windows = $state<Record<string, WinState>>({});
    let topZ = $state(10);
    let gameTitle = $state('');
    /**
     * The game this overlay belongs to
     */
    let ownGameId = '';
    let now = $state(new Date());
    /**
     * Changes on every move / resize / stacking change: the browser webview follows
     */
    let layoutVersion = $state(0);
    /**
     * While dragging / resizing, iframes must not swallow the pointer
     */
    let interacting = $state(false);
    /**
     * Top of the bottom bar: the browser's native webview must stay above it while the overlay is open
     */
    let barTop = $state(Infinity);
    let barEl: HTMLElement | undefined = $state();
    $effect(() => {
        void layoutVersion;
        if (!barEl) return;
        const measure = () => (barTop = barEl ? barEl.getBoundingClientRect().top - 4 : Infinity);
        measure();
        const observer = new ResizeObserver(measure);
        observer.observe(barEl);
        return () => observer.disconnect();
    });

    let unlisten: UnlistenFn[] = [];
    let clockTimer: ReturnType<typeof setInterval> | undefined;


    /**
     * Start place of a panel
     * @param panel: OverlayPanel panel
     * @param index: number position in the list
     * @return WinState Window state
     */
    function defaultWindow(panel: OverlayPanel, index: number): WinState {
        const sw = window.innerWidth || 1920;
        const sh = window.innerHeight || 1080;
        // Free area between the header, clock and the bottom bar, windows start inside it, cascaded
        const top = 80;
        const bottom = sh - BAR_SPACE;
        const offset = (index % 6) * 28;
        const w = Math.round(Math.min(panel === 'chat' ? 900 : panel === 'hud' ? 560 : panel === 'invite' ? 480 : 1150, sw * 0.62));
        const h = Math.round(Math.max(MIN_H, Math.min(panel === 'chat' ? 620 : panel === 'hud' || panel === 'invite' ? 700 : 760, bottom - top - 5 * 28)));
        return {
            panel,
            open: false,
            pinned: false,
            x: Math.max(0, Math.round((sw - w) / 2) - 70 + offset),
            y: top + offset,
            w,
            h,
            z: 10 + index,
            src: PANELS.find((p) => p.panel === panel)?.src ?? ''
        };
    }

    /**
     * Loads saved panel places
     */
    function loadLayout() {
        let saved: Record<string, Partial<WinState>> = {};
        try {
            saved = JSON.parse(localStorage.getItem(LAYOUT_KEY) || '{}');
        } catch {
            saved = {};
        }
        const result: Record<string, WinState> = {};
        PANELS.forEach(({ panel }, i) => {
            const base = defaultWindow(panel, i);
            const s = saved[panel] ?? {};
            // Size / position / pin are remembered, windows start closed except pinned ones
            result[panel] = {
                ...base,
                x: typeof s.x === 'number' ? s.x : base.x,
                y: typeof s.y === 'number' ? s.y : base.y,
                w: typeof s.w === 'number' ? s.w : base.w,
                h: typeof s.h === 'number' ? s.h : base.h,
                pinned: !!s.pinned,
                open: !!s.pinned && !!s.open
            };
        });
        windows = result;
        topZ = 10 + PANELS.length;
        clampAll();
    }

    /**
     * Saves panel places
     */
    function saveLayout() {
        const out: Record<string, Partial<WinState>> = {};
        for (const w of Object.values(windows)) out[w.panel] = { x: w.x, y: w.y, w: w.w, h: w.h, pinned: w.pinned, open: w.open };
        try {
            localStorage.setItem(LAYOUT_KEY, JSON.stringify(out));
        } catch {
            // ignore
        }
    }

    /**
     * Keeps windows on screen, also after the resolution changed
     */
    function clampAll() {
        const sw = window.innerWidth || 1920;
        const sh = window.innerHeight || 1080;
        for (const w of Object.values(windows)) {
            w.w = Math.min(Math.max(MIN_W, w.w), sw);
            w.h = Math.min(Math.max(MIN_H, w.h), sh - 70);
            w.x = Math.min(Math.max(0, w.x), sw - Math.min(w.w, 120));
            w.y = Math.min(Math.max(0, w.y), sh - 70);
        }
    }


    /**
     * Puts a panel on top
     * @param panel: string panel
     */
    function bringToFront(panel: string) {
        const w = windows[panel];
        if (!w || w.z === topZ) return;
        topZ += 1;
        w.z = topZ;
        layoutVersion++;
    }

    /**
     * Opens a panel
     * @param panel: OverlayPanel panel
     * @param src: string page of a plugin panel
     */
    function openPanel(panel: OverlayPanel, src?: string) {
        ensureWindow(panel);
        const w = windows[panel];
        if (!w) return;
        if (src) w.src = src;
        w.open = true;
        bringToFront(panel);
        saveLayout();
        layoutVersion++;
    }

    /**
     * Opens or closes a panel
     * @param panel: OverlayPanel panel
     */
    function togglePanel(panel: OverlayPanel) {
        ensureWindow(panel);
        const w = windows[panel];
        if (!w) return;
        // Open and in front of all other open windows: the bar button closes it, otherwise brings it up
        const front = Object.values(windows).every((o) => o === w || !o.open || o.z < w.z);
        if (w.open && front) closePanel(panel);
        else openPanel(panel);
    }

    /**
     * Closes a panel
     * @param panel: string panel
     */
    function closePanel(panel: string) {
        if (padWindow === panel) {
            padWindow = null;
            setPadNavFocus(barEl?.querySelector<HTMLElement>('button') ?? null);
        }
        const w = windows[panel];
        w.open = false;
        w.pinned = false;
        saveLayout();
        layoutVersion++;
    }

    /**
     * Keeps a panel visible in game
     * @param panel: string panel
     */
    function togglePin(panel: string) {
        windows[panel].pinned = !windows[panel].pinned;
        saveLayout();
    }

    // Drag, title bar and resize, edges / corner with pointer capture
    let action: { panel: string; kind: 'move' | 'e' | 's' | 'se'; sx: number; sy: number; ox: number; oy: number; ow: number; oh: number } | null = null;

    /**
     * Starts moving or resizing
     * @param e: PointerEvent pointer event
     * @param panel: string panel
     * @param kind: 'move' | 'e' | 's' | 'se' move or resize
     */
    function startAction(e: PointerEvent, panel: string, kind: 'move' | 'e' | 's' | 'se') {
        if (e.button !== 0) return;
        if (kind === 'move' && (e.target as HTMLElement).closest('button')) return;
        const w = windows[panel];
        bringToFront(panel);
        action = { panel, kind, sx: e.clientX, sy: e.clientY, ox: w.x, oy: w.y, ow: w.w, oh: w.h };
        interacting = true;
        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        e.preventDefault();
    }

    /**
     * Moves or resizes
     * @param e: PointerEvent pointer event
     */
    function moveAction(e: PointerEvent) {
        if (!action) return;
        const w = windows[action.panel];
        const dx = e.clientX - action.sx;
        const dy = e.clientY - action.sy;
        if (action.kind === 'move') {
            w.x = action.ox + dx;
            w.y = action.oy + dy;
        } else {
            if (action.kind === 'e' || action.kind === 'se') w.w = Math.max(MIN_W, action.ow + dx);
            if (action.kind === 's' || action.kind === 'se') w.h = Math.max(MIN_H, action.oh + dy);
        }
        layoutVersion++;
    }

    /**
     * Ends moving or resizing
     */
    function endAction() {
        if (!action) return;
        action = null;
        interacting = false;
        clampAll();
        saveLayout();
        layoutVersion++;
    }


    /**
     * Windows drawn right now: all open ones while the overlay is open, only pinned ones while closed
     */
    const shown = $derived(Object.values(windows).filter((w) => w.open && (open || w.pinned)));
    const anyPinned = $derived(Object.values(windows).some((w) => w.open && w.pinned));
    /**
     * The statistics line is shown while the overlay is closed, like a pinned window
     */
    const hudShown = $derived($hudSettings.enabled && Object.values($hudSettings.items).some(Boolean));

    $effect(() => {
        if (booted) void invoke('overlay_set_pinned', { pinned: anyPinned || hudShown }).catch(() => {});
    });

    /**
     * The browser webview is native and always above the page: hide it while another window covers it
     */
    const browserVisible = $derived.by(() => {
        void layoutVersion;
        const b = windows.browser;
        if (!b || !shown.includes(b)) return false;
        return !shown.some(
            (w) => w !== b && w.z > b.z && w.x < b.x + b.w && w.x + w.w > b.x && w.y < b.y + b.h && w.y + w.h > b.y
        );
    });

    /**
     * Window whose page gets the controller, null: the overlay itself, bar, window buttons, statistics settings
     */
    let padWindow = $state<string | null>(null);
    /**
     * The controller was used since the overlay opened, shows its hint
     */
    let padUsed = $state(false);

    /**
     * Helper Method: Frame of a window
     * @param panel: string panel
     * @return HTMLIFrameElement | null Frame, null for windows without a page, browser and statistics
     */
    function frameOf(panel: string): HTMLIFrameElement | null {
        return document.querySelector<HTMLIFrameElement>(`iframe.ow-frame[data-panel="${CSS.escape(panel)}"]`);
    }

    /**
     * Helper Method: Sends a message to the page of a window
     * @param panel: string panel
     * @param message: FramePadMessage message
     */
    function postToFrame(panel: string, message: FramePadMessage) {
        frameOf(panel)?.contentWindow?.postMessage(message, window.location.origin);
    }

    /**
     * The controller goes into a window, its page shows the focus
     * @param panel: string panel
     */
    function enterWindow(panel: string) {
        if (!frameOf(panel)) return;
        bringToFront(panel);
        setPadNavFocus(null);
        padWindow = panel;
        postToFrame(panel, { type: 'fream-pad-nav', event: { kind: 'move', dir: 'down' } });
    }

    /**
     * The controller goes back to the overlay, the focus stays on the window it left
     */
    function leaveWindow() {
        if (!padWindow) return;
        const frame = frameOf(padWindow);
        postToFrame(padWindow, { type: 'fream-pad-nav-blur' });
        padWindow = null;
        setPadNavFocus(frame);
    }

    /**
     * LB / RB: the previous or next open window gets the controller
     * @param delta: number -1 or 1
     */
    function cycleWindow(delta: number) {
        const order = [...PANELS, ...pluginPanels].map((p) => p.panel as string)
            .filter((p) => windows[p]?.open && frameOf(p));
        if (!order.length) return;
        const at = padWindow ? order.indexOf(padWindow) : -1;
        const next = order[(at + delta + order.length) % order.length];
        if (padWindow && padWindow !== next) postToFrame(padWindow, { type: 'fream-pad-nav-blur' });
        enterWindow(next);
    }

    /**
     * Controller navigation from the client, only while the overlay is open: Y enters or leaves the window in front,
     * LB / RB switch windows, B on the overlay itself closes it, everything else acts where the controller is
     * @param event: NavEvent
     */
    function onPadNav(event: NavEvent) {
        if (!open) return;
        if (!padUsed) {
            padUsed = true;
            // The first input only shows where the controller is: the first button of the bar
            if (!padWindow && !padNavFocus()) {
                setPadNavFocus(barEl?.querySelector<HTMLElement>('button') ?? null);
                return;
            }
        }
        if (padWindow && !windows[padWindow]?.open) padWindow = null;
        if (event.kind === 'button') {
            if (event.button === 'l1' || event.button === 'r1') {
                cycleWindow(event.button === 'l1' ? -1 : 1);
                return;
            }
            if (event.button === 'y') {
                if (padWindow) {
                    leaveWindow();
                } else {
                    const front = shown.filter((w) => frameOf(w.panel)).sort((a, b) => b.z - a.z)[0];
                    if (front) enterWindow(front.panel);
                }
                return;
            }
        }
        if (padWindow) {
            postToFrame(padWindow, { type: 'fream-pad-nav', event });
            return;
        }
        // A on a window's frame enters it, the frame itself cannot be clicked
        const focused = padNavFocus();
        if (event.kind === 'button' && event.button === 'a' && focused instanceof HTMLIFrameElement && focused.dataset.panel) {
            enterWindow(focused.dataset.panel);
            return;
        }
        handlePadNav(event, closeOverlay);
    }

    /**
     * Closes the overlay
     */
    function closeOverlay() {
        void invoke('overlay_set_open', { open: false });
    }

    /**
     * Closes the overlay when the game gets focus
     */
    function onWindowBlur() {
        setTimeout(() => {
            const el = document.activeElement as HTMLElement | null;
            const panel = el?.tagName === 'IFRAME' ? el.dataset.panel : undefined;
            if (panel) bringToFront(panel);
        });
    }

    /**
     * Pages inside the overlay ask for another overlay window, e.g. chat from a notification / invite
     * @param e: MessageEvent
     */
    function onMessage(e: MessageEvent) {
        if (e.origin !== window.location.origin) return;
        if (e.data?.type === FRAME_PAD_EXIT) {
            if (padWindow && e.source === frameOf(padWindow)?.contentWindow) leaveWindow();
        } else if (e.data?.type === 'fream-overlay-open') openTarget(e.data.panel as OverlayPanel, e.data.chatId);
        else if (e.data?.type === 'fream-overlay-close' && windows[e.data.panel]) closePanel(e.data.panel);
    }

    /**
     * The game asked for its invite dialog, Fream's emulator build: open the overlay with the invite window
     * @param event: GameBridgeEvent
     */
    function onGameInviteDialog(event: GameBridgeEvent) {
        if (!ownGameId || event.gameId !== ownGameId) return;
        void invoke('overlay_set_open', { open: true });
        openPanel('invite', inviteWindowUrl(event));
    }

    /**
     * Opens, or focuses a window, for the chat optionally a specific chat
     * @param panel: OverlayPanel
     * @param chatId: string
     */
    function openTarget(panel: OverlayPanel, chatId?: string) {
        if (!windows[panel]) return;
        if (panel === 'chat' && chatId) {
            if (windows.chat.open) void emit('fream://open-chat', chatId);
            else windows.chat.src = `/screens/chat?chat=${encodeURIComponent(chatId)}`;
        }
        openPanel(panel);
    }


    /**
     * Notification in the overlay
     */
    interface OverlayToast {
        toast: ToastData;
        target: { panel: OverlayPanel; chatId?: string } | null;
    }

    /**
     * The client's notifications: shown bottom right, also while the overlay is closed, input stays with the game
     */
    let toasts = $state<OverlayToast[]>([]);

    $effect(() => {
        if (booted) void invoke('overlay_set_notifying', { notifying: toasts.length > 0 }).catch(() => {});
    });

    /**
     * Shows a notification
     * @param item: OverlayToast notification
     */
    function showToast(item: OverlayToast) {
        toasts = [item, ...toasts.filter((t) => t.toast.id !== item.toast.id)].slice(0, 5);
        setTimeout(() => dismissToast(item.toast.id), TOAST_MS);
    }

    /**
     * Hides a notification
     * @param id: string id
     */
    function dismissToast(id: string) {
        toasts = toasts.filter((t) => t.toast.id !== id);
    }

    /**
     * Opens the panel of a notification
     * @param item: OverlayToast notification
     */
    function clickToast(item: OverlayToast) {
        dismissToast(item.toast.id);
        if (item.target) openTarget(item.target.panel, item.target.chatId);
    }


    const BOOTSTRAP_TIMEOUT_MS = 5000;

    /**
     * Takes over the client's storage, login, server, language, settings before any page loads
     */
    async function bootstrap() {
        try {
            // The overlay page itself runs in the main frame: client commands go explicitly over the bridge
            // Bounded: without an answer the overlay still opens, with the state it has instead of staying empty
            const snapshot = (await Promise.race([
                invoke('overlay_forward_invoke', { cmd: '__overlay_bootstrap', args: {} }),
                new Promise((_, reject) => setTimeout(() => reject(new Error('no answer')), BOOTSTRAP_TIMEOUT_MS))
            ])) as Record<string, string | null>;
            const local = (window as any).__frOverlayLocalStorage;
            for (const [key, value] of Object.entries(snapshot)) {
                if (key.startsWith('fream_overlay_layout')) continue;
                if (value === null) local?.remove(key);
                else if (local) local.set(key, value);
                else localStorage.setItem(key, value);
            }
            const lang = snapshot['app_lang'];
            if (lang) locale.set(lang);
            (window as any).__frOverlayStorageSync = true;
        } catch (e) {
            uiLog(`[overlay] could not take over the client state: ${e}`);
        }
    }

    /**
     * Loads the title of the game
     * @param gameId: string game id
     */
    async function loadGameTitle(gameId: string) {
        if (!gameId) return;
        try {
            const game = (await fetchAllGames()).find((g) => g.id === gameId);
            gameTitle = game?.title ?? '';
        } catch {
            gameTitle = '';
        }
    }

    onMount(async () => {
        document.documentElement.classList.add('overlay-root');
        // Opening / closing works from the start, also while the client's state is still being taken over
        unlisten.push(
            await listen<{ open: boolean }>('overlay://state', async (e) => {
                const wasOpen = open;
                open = e.payload.open;
                if (wasOpen && !open) {
                    (document.activeElement as HTMLElement | null)?.blur?.();
                    if (padWindow) postToFrame(padWindow, { type: 'fream-pad-nav-blur' });
                    padWindow = null;
                    padUsed = false;
                    setPadNavFocus(null);
                }
                await tick();
                layoutVersion++;
            })
        );
        const state = (await invoke('overlay_get_state').catch(() => ({ open: false, gameId: '' }))) as {
            open: boolean;
            gameId: string;
        };
        open = state.open;
        ownGameId = state.gameId;

        await bootstrap();
        hotkey = overlayHotkey();
        padHotkey = overlayPadHotkey();
        reloadHudSettings();
        loadLayout();
        void loadGameTitle(state.gameId);
        unlisten.push(
            await listen<{ gameId: string }>('overlay://hello', (e) => {
                ownGameId = e.payload.gameId;
                void loadGameTitle(e.payload.gameId);
            })
        );
        unlisten.push(await listen<GameBridgeEvent>('fream://game-invite-dialog', (e) => onGameInviteDialog(e.payload)));
        unlisten.push(await listen<OverlayToast>('fream://overlay-toast', (e) => showToast(e.payload)));
        unlisten.push(await listen<NavEvent>('fream://pad-nav', (e) => onPadNav(e.payload)));
        // The client's storage changed, language, settings, login: take it over, written locally only, no echo;
        // the overlay's windows follow through the 'storage' event
        unlisten.push(
            await listen<{ key: string; value: string | null }>('fream://storage-changed', (e) => {
                const { key, value } = e.payload;
                if (key.startsWith('fream_overlay_layout')) return;
                const local = (window as any).__frOverlayLocalStorage;
                if (value === null) local?.remove(key);
                else local?.set(key, value);
                if (key === 'app_lang' && value && value !== $locale) locale.set(value);
                if (key === HUD_STORAGE_KEY) reloadHudSettings();
                if (key === OVERLAY_PAD_HOTKEY_KEY) padHotkey = value || DEFAULT_OVERLAY_PAD_HOTKEY;
                if (key === OVERLAY_HOTKEY_KEY) {
                    hotkey = value || DEFAULT_OVERLAY_HOTKEY;
                    invoke('overlay_apply_hotkey', { hotkey }).catch((err) => uiLog(`[overlay] hotkey ${hotkey}: ${err}`));
                }
            })
        );
        window.addEventListener('message', onMessage);
        window.addEventListener('blur', onWindowBlur);
        window.addEventListener('resize', () => {
            clampAll();
            layoutVersion++;
        });
        clockTimer = setInterval(() => (now = new Date()), 10_000);
        booted = true;
    });

    onDestroy(() => {
        unlisten.forEach((fn) => fn());
        clearInterval(clockTimer);
        window.removeEventListener('message', onMessage);
        window.removeEventListener('blur', onWindowBlur);
    });

    const timeText = $derived(now.toLocaleTimeString($locale || 'en', { hour: '2-digit', minute: '2-digit' }));
    const dateText = $derived(now.toLocaleDateString($locale || 'en', { weekday: 'long', day: 'numeric', month: 'long' }));
</script>

<svelte:window onpointermove={moveAction} onpointerup={endAction} onpointercancel={endAction} />

<div class="ov" class:open class:interacting>
    {#if open}
        <div class="ov-dim"></div>
        <header class="ov-top">
            <div class="ov-brand">
                <span class="ov-logo">FREAM</span>
                {#if gameTitle}<span class="ov-game">{gameTitle}</span>{/if}
            </div>
            <div class="ov-clock">
                <span class="ov-time">{timeText}</span>
                <span class="ov-date">{dateText}</span>
            </div>
        </header>
    {/if}

    {#if booted}
        {#each Object.values(windows) as w (w.panel)}
            {#if w.open}
                <section
                        class="ow"
                        class:hidden-window={!shown.includes(w)}
                        class:passive={!open}
                        class:front={w.z === topZ}
                        style="left: {w.x}px; top: {w.y}px; width: {w.w}px; height: {w.h}px; z-index: {w.z};"
                        aria-label={panelLabel(w.panel)}
                >
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <div class="ow-bar" onpointerdown={(e) => startAction(e, w.panel, 'move')}>
                        <span class="ow-title">{panelLabel(w.panel)}</span>
                        <button
                                type="button"
                                class="ow-btn"
                                class:active={w.pinned}
                                onclick={() => togglePin(w.panel)}
                                title={w.pinned ? $t('overlay.unpin') : $t('overlay.pin')}
                                aria-label={w.pinned ? $t('overlay.unpin') : $t('overlay.pin')}
                                aria-pressed={w.pinned}
                        >
                            <svg viewBox="0 0 24 24" width="14" height="14" fill={w.pinned ? 'currentColor' : 'none'} stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true">
                                <path d="M9 3h6l-1 6 4 4H6l4-4z"/>
                                <path d="M12 13v8" stroke-linecap="round"/>
                            </svg>
                        </button>
                        <button type="button" class="ow-btn" onclick={() => closePanel(w.panel)} title={$t('common.close')} aria-label={$t('common.close')}>
                            <svg viewBox="0 0 12 12" width="11" height="11" aria-hidden="true"><path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
                        </button>
                    </div>
                    <div class="ow-body">
                        {#if w.panel === 'hud'}
                            <OverlayHudSettings />
                        {:else if w.panel === 'browser'}
                            <OverlayBrowser visible={browserVisible && !interacting} {layoutVersion} clipBottom={open ? barTop : Infinity} edge={open ? 6 : 0} />
                        {:else}
                            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                            <iframe class="ow-frame" class:pad-inside={padWindow === w.panel} title={w.panel} src={w.src} data-panel={w.panel} tabindex="0"></iframe>
                        {/if}
                    </div>
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <div class="ow-resize e" onpointerdown={(e) => startAction(e, w.panel, 'e')}></div>
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <div class="ow-resize s" onpointerdown={(e) => startAction(e, w.panel, 's')}></div>
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <div class="ow-resize se" onpointerdown={(e) => startAction(e, w.panel, 'se')}></div>
                </section>
            {/if}
        {/each}
    {/if}

    {#if open}
        <nav class="ov-bar" aria-label={$t('overlay.bar')} bind:this={barEl}>
            {#each [...BAR_PANELS, ...pluginPanels] as p (p.panel)}
                <button
                        type="button"
                        class="ov-bar-btn"
                        class:active={windows[p.panel]?.open}
                        onclick={() => togglePanel(p.panel)}
                >
                    <span class="ov-bar-icon" aria-hidden="true">
                        {#if p.panel === 'library'}
                            <svg viewBox="0 0 24 24"><rect x="3" y="4" width="4" height="16" rx="1"/><rect x="9" y="4" width="4" height="16" rx="1"/><path d="M15.5 5.5l3.8-1 3 15.5-3.8 1z"/></svg>
                        {:else if p.panel === 'catalog'}
                            <svg viewBox="0 0 24 24"><path d="M4 7h16l-1.5 12a2 2 0 0 1-2 1.7h-9a2 2 0 0 1-2-1.7z"/><path d="M8.5 7a3.5 3.5 0 0 1 7 0"/></svg>
                        {:else if p.panel === 'downloads'}
                            <svg viewBox="0 0 24 24"><path d="M12 3v12M7 10l5 5 5-5"/><path d="M4 19h16"/></svg>
                        {:else if p.panel === 'profile'}
                            <svg viewBox="0 0 24 24"><circle cx="12" cy="8" r="4"/><path d="M4 21c0-4.4 3.6-8 8-8s8 3.6 8 8"/></svg>
                        {:else if p.panel === 'settings'}
                            <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg>
                        {:else if p.panel === 'chat'}
                            <svg viewBox="0 0 24 24"><path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/></svg>
                        {:else if p.panel === 'hud'}
                            <svg viewBox="0 0 24 24"><path d="M4 18a8 8 0 1 1 16 0"/><path d="M12 18l4-6"/><path d="M7 18h0M17 18h0"/></svg>
                        {:else if p.panel.startsWith('plugin:')}
                            <svg viewBox="0 0 24 24"><path d="M10 4h4v3a2 2 0 1 0 4 0V4h2v6h-3a2 2 0 1 0 0 4h3v6h-6v-3a2 2 0 1 0-4 0v3H4v-6h3a2 2 0 1 0 0-4H4V4z"/></svg>
                        {:else if p.panel === 'multiplayer'}
                            <svg viewBox="0 0 24 24"><circle cx="9" cy="8" r="3.5"/><path d="M2.5 20c0-3.6 2.9-6.5 6.5-6.5s6.5 2.9 6.5 6.5"/><circle cx="17" cy="9" r="2.5"/><path d="M16 13.6c3 .3 5.5 2.8 5.5 6"/></svg>
                        {:else}
                            <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/></svg>
                        {/if}
                    </span>
                    <span class="ov-bar-label">{panelLabel(p.panel)}</span>
                </button>
            {/each}
            <span class="ov-bar-sep" aria-hidden="true"></span>
            <button type="button" class="ov-bar-btn ov-close" onclick={closeOverlay} title={$t('overlay.close_hint', { values: { key: formatHotkey(hotkey, $t), pad: formatPadHotkey(padHotkey, $t) } })}>
                <span class="ov-bar-icon" aria-hidden="true">
                    <svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg>
                </span>
                <span class="ov-bar-label">{$t('overlay.close')}</span>
            </button>
        </nav>
        <div class="ov-hint">
            {$t('overlay.close_hint', { values: { key: formatHotkey(hotkey, $t), pad: formatPadHotkey(padHotkey, $t) } })}
            {#if padUsed}<span class="ov-pad-hint">{$t(padWindow ? 'overlay.pad_hint_window' : 'overlay.pad_hint')}</span>{/if}
        </div>
    {/if}

    {#if booted}<OverlayHud overlayOpen={open} />{/if}

    {#if toasts.length > 0}
        <div class="ov-toasts" class:open>
            {#each toasts as item (item.toast.id)}
                <ToastCard toast={item.toast} onclick={() => open && clickToast(item)} />
            {/each}
        </div>
    {/if}
</div>

<style>
    /* Transparent page: gamescope shows the game wherever nothing is drawn. */
    :global(html.overlay-root),
    :global(html.overlay-root body) {
        margin: 0;
        width: 100%;
        height: 100%;
        overflow: hidden;
        background: transparent !important;
        user-select: none;
    }

    .ov {
        position: fixed;
        inset: 0;
        font-family: "Motiva Sans", Arial, sans-serif;
        color: #ffffff;
    }

    .ov-dim {
        position: absolute;
        inset: 0;
        background: radial-gradient(ellipse at center, rgba(10, 14, 20, 0.55) 0%, rgba(6, 8, 12, 0.82) 100%);
        animation: ov-fade 0.12s ease-out;
    }

    @keyframes ov-fade {
        from { opacity: 0; }
        to { opacity: 1; }
    }

    .ov-top {
        position: absolute;
        top: 0;
        left: 0;
        right: 0;
        display: flex;
        justify-content: space-between;
        align-items: flex-start;
        padding: 22px 32px;
        pointer-events: none;
    }

    .ov-brand {
        display: flex;
        flex-direction: column;
        gap: 4px;
    }

    .ov-logo {
        font-size: 1.4rem;
        font-weight: 800;
        letter-spacing: 0.25em;
        color: #66c0f4;
    }

    .ov-game {
        font-size: 1rem;
        color: #c6d4df;
    }

    .ov-clock {
        display: flex;
        flex-direction: column;
        align-items: flex-end;
    }

    .ov-time {
        font-size: 2rem;
        font-weight: 300;
    }

    .ov-date {
        font-size: 0.85rem;
        color: #8f98a0;
    }

    /* --- Windows --- */

    .ow {
        position: absolute;
        display: flex;
        flex-direction: column;
        background: #171a21;
        border: 1px solid rgba(255, 255, 255, 0.12);
        border-radius: 6px;
        box-shadow: 0 18px 50px rgba(0, 0, 0, 0.65);
        overflow: hidden;
    }

    .ow.front {
        border-color: rgba(102, 192, 244, 0.45);
    }

    .ow.hidden-window {
        display: none;
    }

    /* Overlay closed: pinned windows are only shown (input belongs to the game). */
    .ow.passive {
        box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
        border-color: rgba(255, 255, 255, 0.08);
    }

    .ow.passive .ow-bar {
        display: none;
    }

    .ow-bar {
        display: flex;
        align-items: center;
        gap: 4px;
        height: 34px;
        padding: 0 6px 0 12px;
        background: linear-gradient(to bottom, #232a35, #1b2129);
        border-bottom: 1px solid rgba(255, 255, 255, 0.06);
        cursor: move;
        flex-shrink: 0;
    }

    .ow-title {
        flex: 1;
        font-size: 0.8rem;
        font-weight: 600;
        letter-spacing: 0.06em;
        text-transform: uppercase;
        color: #c6d4df;
        overflow: hidden;
        white-space: nowrap;
        text-overflow: ellipsis;
    }

    .ow-btn {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 28px;
        height: 26px;
        margin: 0;
        padding: 0;
        background: none;
        border: none;
        border-radius: 4px;
        color: #8f98a0;
        cursor: pointer;
    }

    .ow-btn:hover {
        background: rgba(255, 255, 255, 0.08);
        color: #ffffff;
    }

    .ow-btn.active {
        color: #66c0f4;
    }

    .ow-body {
        position: relative;
        flex: 1;
        min-height: 0;
    }

    .ow-frame {
        display: block;
        width: 100%;
        height: 100%;
        border: none;
        background: #171a21;
    }

    /* An iframe paints over its own outline: the window shows that the controller is inside or on it */
    .ow:has(.ow-frame.pad-inside),
    .ow:has(:global(.ow-frame.pad-focus)) {
        border-color: #66c0f4;
        box-shadow: 0 0 0 2px #66c0f4, 0 18px 50px rgba(0, 0, 0, 0.65);
    }

    .ov-pad-hint::before {
        content: "\00b7";
        margin: 0 8px;
    }

    .interacting .ow-frame {
        pointer-events: none;
    }

    .ow-resize {
        position: absolute;
        z-index: 2;
    }

    .ow-resize.e {
        top: 34px;
        right: 0;
        bottom: 10px;
        width: 6px;
        cursor: ew-resize;
    }

    .ow-resize.s {
        left: 0;
        right: 10px;
        bottom: 0;
        height: 6px;
        cursor: ns-resize;
    }

    .ow-resize.se {
        right: 0;
        bottom: 0;
        width: 14px;
        height: 14px;
        cursor: nwse-resize;
    }

    .ow.passive .ow-resize {
        display: none;
    }

    /* --- Notifications (bottom right; above the bar while the overlay is open) --- */

    .ov-toasts {
        position: absolute;
        right: 16px;
        bottom: 24px;
        z-index: 100000;
        display: flex;
        flex-direction: column-reverse;
        align-items: flex-end;
        gap: 8px;
        pointer-events: none;
    }

    .ov-toasts.open {
        bottom: 140px;
    }

    .ov-toasts :global(.fream-toast-card) {
        pointer-events: auto;
        animation-name: -global-ov-toast-in;
    }

    @keyframes -global-ov-toast-in {
        from {
            transform: translateX(24px);
            opacity: 0;
        }
        to {
            transform: translateX(0);
            opacity: 1;
        }
    }

        /* --- Bottom bar --- */

    .ov-bar {
        position: absolute;
        left: 50%;
        bottom: 34px;
        transform: translateX(-50%);
        z-index: 100000;
        display: flex;
        align-items: stretch;
        gap: 4px;
        padding: 8px 10px;
        background: rgba(23, 26, 33, 0.92);
        border: 1px solid rgba(255, 255, 255, 0.1);
        border-radius: 10px;
        box-shadow: 0 12px 40px rgba(0, 0, 0, 0.6);
    }

    .ov-bar-btn {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 5px;
        min-width: 82px;
        margin: 0;
        padding: 8px 10px 7px;
        background: none;
        border: 1px solid transparent;
        border-radius: 6px;
        color: #c6d4df;
        font-size: 0.72rem;
        cursor: pointer;
    }

    .ov-bar-btn:hover {
        background: rgba(255, 255, 255, 0.07);
        color: #ffffff;
    }

    .ov-bar-btn.active {
        background: rgba(102, 192, 244, 0.16);
        border-color: rgba(102, 192, 244, 0.4);
        color: #ffffff;
    }

    .ov-bar-icon svg {
        width: 24px;
        height: 24px;
        fill: none;
        stroke: currentColor;
        stroke-width: 1.7;
        stroke-linecap: round;
        stroke-linejoin: round;
    }

    .ov-bar-sep {
        width: 1px;
        margin: 6px 4px;
        background: rgba(255, 255, 255, 0.12);
    }

    .ov-close:hover {
        background: rgba(239, 68, 68, 0.18);
    }

    .ov-hint {
        position: absolute;
        left: 50%;
        bottom: 10px;
        transform: translateX(-50%);
        font-size: 0.72rem;
        color: #8f98a0;
        z-index: 100000;
        pointer-events: none;
    }
</style>
