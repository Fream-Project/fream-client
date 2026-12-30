<script lang="ts">
    import '../app.css';
    import '#lib/styles/layout.css';
    import '#lib/styles/notifications.css';
    import { installFramePadNav, installPadNav } from '#lib/padNav.ts';
    import '#lib/i18n.ts';
    import Titlebar from '#lib/components/Titlebar.svelte';
    import UserHoverCardHost from '#lib/components/UserHoverCardHost.svelte';
    import SaveConflictHost from '#lib/components/SaveConflictHost.svelte';
    import DialogHost from '#lib/components/DialogHost.svelte';
    import { statusText } from '#lib/saveTexts.ts';
    import type { SyncReport } from '#lib/types.ts';
    import ToastCard, { type DetailIcon, type ToastData } from '#lib/components/ToastCard.svelte';

    import { pageOverrides, applyNotificationInterceptors } from '#lib/plugins/uiPlugins.ts';
    import PluginPageOverride from '#lib/components/plugins/PluginPageOverride.svelte';
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import { loadClientPlugins, clearClientPlugins } from '#lib/plugins/clientPlugins.ts';
    import { deliverPluginMessage } from '#lib/plugins/bridge.ts';
    import { createNotificationShower, parseNotification, pickText, safeLink, type PluginNotificationData } from '#lib/pluginNotifications.ts';
    import PluginHost from '#lib/components/plugins/PluginHost.svelte';
    import PluginConsentDialog from '#lib/components/plugins/PluginConsentDialog.svelte';
    import PluginDownloads from '#lib/components/plugins/PluginDownloads.svelte';
    import { refreshPermissions, clearPermissions, can } from '#lib/stores/permissionStore.ts';
    import { onMount, onDestroy } from 'svelte';
    import { waitLocale, t, locale } from 'svelte-i18n';
    import { afterNavigate, goto, preloadCode } from '$app/navigation';
    import { page } from '$app/state';
    import type { RouteId } from '$app/types';
    import Navbar from '#lib/components/Navbar.svelte';
    import VersionMismatchDialog from '#lib/components/VersionMismatchDialog.svelte';
    import { compareOverall, fetchBackendVersion, overallVersion, type VersionMismatch } from '#lib/versionCheck.ts';
    import { getVersion } from '@tauri-apps/api/app';

    import { invoke } from '@tauri-apps/api/core';
    import { getCurrentWindow } from '@tauri-apps/api/window';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import {
        downloadStore,
        runOverlayDownloadOp,
        reloadDownloadSettings,
        DOWNLOAD_QUEUE_EVENT,
        type OverlayDownloadOp
    } from '#lib/stores/downloadStore.ts';
    import { hydrateLibrary, startLibraryWatch, syncLibraryScope } from '#lib/stores/libraryStore.ts';
    import { ACTIVE_SERVER_KEY, DEFAULT_SERVER, reportStorageRoot, normalizeServerUrl } from '#lib/tauri/scope.ts';
    import { fetchUserProfile, fetchAllGames, fetchCurrentUserId } from '#lib/api.ts';
    import {
        reconnectReconfiguredLan,
        parseLobbyInviteText,
        parseGameInviteText,
        type GameBridgeEvent
    } from '#lib/api/multiplayer.ts';
    import { forwardGameInvite, inviteWindowUrl } from '#lib/gameInvites.ts';
    import { resolveUser } from '#lib/users.ts';
    import { startJankMonitor } from '#lib/uiDiagnostics.ts';
    import { OVERLAY_ENABLED_KEY, overlayHotkey, overlayPadExclusive, overlayPadHotkey, type OverlayPanel } from '#lib/overlaySettings.ts';
    import { emit } from '@tauri-apps/api/event';

    import {
        validateSession,
        type SessionState,
        decorateRestoredDownloads,
        openChatWindow,
        openMultiplayerWindow,
        openGameInviteWindow,
        normalizeType
    } from '#lib/utils/layout.ts';

    let ready = false;
    let unlistenSystem: UnlistenFn | null = null;
    let unlistenChat: UnlistenFn | null = null;
    let unlistenLanReconfigured: UnlistenFn | null = null;
    let unlistenGameInvites: UnlistenFn[] = [];
    let currentUserId = '';

    let gamesCache: Map<string, string> = new Map();

    /**
     * Warning at start when the overall version of client and backend differ, null when they match
     */
    let versionMismatch: { mismatch: VersionMismatch; backendVersion: string } | null = null;

    /**
     * Helper Method: Compares the overall version of this client with the one of the backend, once at start, an
     * unreachable server or an unknown version is not reported
     * @param server: string server URL
     */
    async function checkBackendVersion(server: string) {
        const backend = await fetchBackendVersion(server);
        let client: string | null = null;
        try {
            client = await getVersion();
        } catch {}
        const mismatch = compareOverall(client, backend);
        const backendOverall = overallVersion(backend);
        if (mismatch && backendOverall) versionMismatch = { mismatch, backendVersion: backendOverall };
    }


    /**
     * Shown toast
     */
    interface ActiveToast extends ToastData {
        /**
         * Click action, e.g. open the chat, the toast closes on click
         */
        onClick?: () => void;
    }
    let toasts: ActiveToast[] = [];

    /**
     * Path and route of the current page. This component uses $: statements, they do not follow `page` from
     * $app/state, so both are copied after every navigation
     */
    let pathname = page.url.pathname;
    let routeId = page.route.id;
    afterNavigate(() => {
        pathname = page.url.pathname;
        routeId = page.route.id;
    });

    $: isAuthPage = pathname.includes('/screens/authentication');
    $: isChatWindow = pathname.includes('/screens/chat');
    $: isMultiplayerWindow =
        pathname.includes('/screens/multiplayer') || pathname.includes('/screens/game-invite');
    $: isNotificationWindow = pathname.includes('/screens/notification');
    /**
     * The in-game overlay itself, own process, transparent, see src-tauri/src/overlay
     */
    $: isOverlayWindow = pathname.startsWith('/overlay');
    /**
     * A Fream page inside a window of the in-game overlay, iframe: no title bar, navigation or footer
     */
    const isEmbedded = typeof window !== 'undefined' && window.self !== window.top;
    /**
     * The main window, Tauri label "main", only it shows notifications and handles app-wide events, chat,
     * multiplayer and stream windows run the same layout but must not
     */
    const isMainWindow = getCurrentWindow().label === 'main';

    $: showNavAndFooter = ready && !isEmbedded && !isAuthPage && !isChatWindow && !isMultiplayerWindow && !isNotificationWindow;
    $: activeDownloads = $downloadStore.filter(d => d.status === 'active' || d.status === 'queued');

    /**
     * Notifications are on
     * @return boolean true if on
     */
    function getNotificationsEnabled(): boolean {
        const val = localStorage.getItem('notifications_enabled');
        return val === null ? true : val === 'true';
    }

    /**
     * Notification sound is on
     * @return boolean true if on
     */
    function getPlayNotificationSound(): boolean {
        const val = localStorage.getItem('notification_sound');
        return val === null ? true : val === 'true';
    }

    /**
     * Notification volume
     * @return number 0 to 1
     */
    function getNotificationVolume(): number {
        const volume = localStorage.getItem('notification_volume');
        return volume !== null ? parseFloat(volume) : 0.5;
    }

    /**
     * Plays the notification sound
     */
    function playNotificationSound() {
        if (!getPlayNotificationSound()) return;

        const volume = getNotificationVolume();
        if (volume <= 0) return;

        try {
            const audio = new Audio('/notification.mp3');
            audio.volume = volume;
            audio.play().catch(err => console.warn('Cant play audio:', err));
        } catch (e) {
            console.error('Audio-Error:', e);
        }
    }

    /**
     * Shows a toast
     * @param username: string user
     * @param action: string what happened
     * @param detail: string detail text
     * @param statusClass: 'in-game' | 'online' | 'offline' status color
     * @param avatarUrl: string | null avatar
     * @param extra: object icon and click handler
     */
    function showToast(
        username: string,
        action: string,
        detail?: string,
        statusClass: 'in-game' | 'online' | 'offline' = 'online',
        avatarUrl?: string | null,
        extra: {
            detailIcon?: DetailIcon;
            onClick?: () => void;
            userId?: string;
            /**
             * What a click on this notification opens in the in-game overlay
             */
            overlayTarget?: { panel: OverlayPanel; chatId?: string };
        } = {}
    ) {
        if (!getNotificationsEnabled()) return;

        // ui plugins may change or swallow notifications
        const intercepted = applyNotificationInterceptors({ title: username, action, detail: detail || '', kind: statusClass });
        if (!intercepted) return;
        username = intercepted.title;
        action = intercepted.action;
        detail = intercepted.detail;

        playNotificationSound();

        const id = Math.random().toString(36).substring(2, 9);
        const { overlayTarget, ...rest } = extra;
        const newToast: ActiveToast = {
            id,
            username,
            action,
            detail: detail || '',
            statusClass,
            avatarUrl,
            clickable: !!rest.onClick,
            ...rest
        };

        // The in-game overlay of a running game shows it too, forwarded by the overlay bridge
        const { onClick: _onClick, ...data } = newToast;
        void emit('fream://overlay-toast', { toast: { ...data, clickable: !!overlayTarget }, target: overlayTarget ?? null }).catch(() => {});

        toasts = [newToast, ...toasts];

        setTimeout(() => dismissToast(id), 5000);
    }

    /**
     * Hides a toast
     * @param id: string toast id
     */
    function dismissToast(id: string) {
        toasts = toasts.filter(t => t.id !== id);
    }

    /**
     * Runs the click of a toast
     * @param toast: ActiveToast toast
     */
    function clickToast(toast: ActiveToast) {
        dismissToast(toast.id);
        toast.onClick?.();
    }

    /**
     * Game a user plays
     * @param userUUID: string user id
     * @return Promise<string | null> Title, null if none
     */
    async function getGameTitleForUser(userUUID: string): Promise<string | null> {
        try {
            if (gamesCache.size === 0) {
                const games = await fetchAllGames();
                games.forEach(g => gamesCache.set(g.id, g.title));
            }

            const userProfile = await fetchUserProfile(userUUID);
            const playingGame = (userProfile.ownedGames || []).find((og: any) => og.playing);

            if (playingGame && gamesCache.has(playingGame.gameUUID)) {
                return gamesCache.get(playingGame.gameUUID) || null;
            }
        } catch (e) {
            console.error('Failed to resolve game title for user:', e);
        }
        return null;
    }

    /**
     * The logged-in user, set at login, the listeners are set up before a login made after the start
     * @return string
     */
    function myUserId(): string {
        return localStorage.getItem('userId') || currentUserId;
    }

    /**
     * Notifications of plugins: shown once as a toast, a click opens their link
     */
    const pluginNotifications = createNotificationShower((n: PluginNotificationData) => {
        const link = safeLink(n.link);
        showToast(pickText(n.title, $locale), pickText(n.text, $locale), undefined, 'online', null,
            link ? { onClick: () => void goto(link) } : {});
    });

    /**
     * Listens for friend and message events
     */
    async function setupNotificationListeners() {
        try {
            currentUserId = await fetchCurrentUserId();
        } catch {
            currentUserId = localStorage.getItem('userId') || '';
        }

        unlistenSystem = await listen('fream://system-event', async (event: any) => {
            let rawMsg = event.payload;
            if (typeof rawMsg === 'string') {
                try { rawMsg = JSON.parse(rawMsg); } catch (e) {}
            }

            const sysMsg = rawMsg?.message || rawMsg;
            if (!sysMsg) return;

            const rawType = sysMsg.systemMessageType || sysMsg.type || sysMsg.messageType;
            // Messages of backend plugins, plugin.<id>.<type> go to the plugin's client part, not a toast
            if (typeof rawType === 'string' && rawType.startsWith('plugin.')) {
                deliverPluginMessage(rawType, sysMsg.payload);
                return;
            }
            if (rawType === 'NOTIFICATION') {
                const notification = parseNotification(sysMsg.payload);
                if (notification) pluginNotifications.handle(notification);
                return;
            }

            void hydrateLibrary();

            const type = normalizeType(rawType);
            const senderId = sysMsg.senderId || sysMsg.senderUUID;

            if (senderId && senderId === myUserId()) return;

            const sender = senderId ? await resolveUser(senderId) : null;
            const senderName = sender?.name ?? (sysMsg.senderName || $t('common.unknown'));
            const avatarUrl = sender?.avatarUrl ?? null;
            const extraData = sysMsg.data || sysMsg.content || sysMsg.commentText || "";

            switch (type) {
                case 'GAME_STARTED':
                case 'GAMESTARTED': {
                    let gameTitle = extraData;
                    if ((!gameTitle || gameTitle === 'ein Spiel') && senderId) {
                        const resolvedTitle = await getGameTitleForUser(senderId);
                        if (resolvedTitle) gameTitle = resolvedTitle;
                    }
                    showToast(senderName, $t('notification.game_started_title'), gameTitle || $t('notification.game_started_body'), 'in-game', avatarUrl, { userId: senderId });
                    break;
                }

                case 'GAME_ENDED':
                case 'GAMEENDED':
                    break;

                case 'FRIEND_REQUEST':
                case 'FRIENDREQUEST':
                    // Requests are answered in "Friends & Chat".
                    showToast(senderName, $t('notification.friend_request_title'), $t('notification.friend_request_body'), 'online', avatarUrl,
                        { userId: senderId, onClick: () => void openChatWindow(), overlayTarget: { panel: 'chat' } });
                    break;

                case 'FRIEND_REQUEST_ACCEPTED':
                case 'FRIENDREQUESTACCEPTED':
                    showToast(senderName, $t('notification.friend_accepted_title'), $t('notification.friend_accepted_body'), 'online', avatarUrl, { userId: senderId });
                    break;

                case 'FRIEND_REQUEST_DECLINED':
                case 'FRIENDREQUESTDECLINED':
                    showToast(senderName, $t('notification.friend_declined_title'), $t('notification.friend_declined_body'), 'offline', avatarUrl, { userId: senderId });
                    break;

                case 'COMMENT_RECEIVED':
                case 'COMMENTRECEIVED':
                    showToast(senderName, $t('notification.comment_title'), extraData || $t('notification.comment_body'), 'online', avatarUrl,
                        { userId: senderId, onClick: () => void goto('/screens/profile/me'), overlayTarget: { panel: 'profile' } });
                    break;

                case 'ONLINE':
                    showToast(senderName, $t('notification.online_body'), undefined, 'online', avatarUrl, { userId: senderId });
                    break;

                case 'OFFLINE':
                    showToast(senderName, $t('notification.offline_body'), undefined, 'offline', avatarUrl, { userId: senderId });
                    break;

                default:
                    showToast(senderName, rawType || $t('notification.generic_title'), extraData, 'online', avatarUrl, { userId: senderId });
                    break;
            }
        });

        unlistenChat = await listen('fream://chat-message', async (event: any) => {
            let rawMsg = event.payload;
            if (typeof rawMsg === 'string') {
                try { rawMsg = JSON.parse(rawMsg); } catch (e) {}
            }

            const msgObj = rawMsg?.message || rawMsg;
            const senderId = msgObj?.senderId || rawMsg?.senderId;

            if (senderId && senderId !== myUserId()) {
                const sender = await resolveUser(senderId);
                const chatId: string | undefined = rawMsg?.chatIds?.[0];

                let detailText = '';
                let detailIcon: DetailIcon | undefined;
                const content = msgObj?.content;
                const mediaId = msgObj?.mediaId;
                const mime = msgObj?.mimeType || '';

                const lobbyInvite = typeof content === 'string' ? parseLobbyInviteText(content.trim()) : null;
                const gameInvite = typeof content === 'string' ? parseGameInviteText(content.trim()) : null;

                if (gameInvite) {
                    // Invites are stored as placeholders the chat renders as cards: show what they mean
                    detailText = `${$t('multiplayer.game_invite_title')}: ${gameInvite.gameTitle}`;
                } else if (lobbyInvite) {
                    detailText = `${$t('multiplayer.chat_invite_title')}: ${lobbyInvite.lobbyName}`;
                } else if (content && typeof content === 'string' && content.trim()) {
                    const firstLine = content.trim().split('\n')[0];
                    detailText = firstLine.length > 40 ? firstLine.substring(0, 37) + '...' : firstLine;
                    if (mediaId) detailIcon = 'paperclip';
                } else if (mediaId) {
                    if (mime.startsWith('image/')) {
                        detailIcon = 'image';
                        detailText = $t('notification.new_image');
                    } else if (mime.startsWith('video/')) {
                        detailIcon = 'video';
                        detailText = $t('notification.new_video');
                    } else if (mime.startsWith('audio/')) {
                        detailIcon = 'audio';
                        detailText = $t('notification.new_audio');
                    } else {
                        detailIcon = 'file';
                        detailText = $t('notification.new_file');
                    }
                } else {
                    detailText = $t('notification.new_message');
                }

                showToast(sender.name, $t('notification.chat_message_title'), detailText, 'online', sender.avatarUrl, {
                    userId: senderId,
                    detailIcon,
                    onClick: () => void openChatWindow(chatId),
                    overlayTarget: { panel: 'chat', chatId }
                });
            }
        });
    }

    /**
     * Screens of the main window whose code is loaded during start-up, see `onMount`. Route ids, not paths
     */
    const PRELOADED_SCREENS: RouteId[] = [
        '/screens/library',
        '/screens/library/game/[id]',
        '/screens/catalog',
        '/screens/catalog/game/[id]',
        '/screens/downloads',
        '/screens/settings',
        '/screens/settings/executors',
        '/screens/settings/runtime',
        '/screens/profile/me',
        '/screens/profile/edit',
        '/screens/profile/[id]'
    ];

    /**
     * Loads the main screens early
     */
    async function preloadScreens() {
        const started = performance.now();
        const results = await Promise.allSettled(PRELOADED_SCREENS.map((path) => preloadCode(path)));
        const failed = results.filter((r) => r.status === 'rejected').length;
        console.info(`[startup] preloaded ${PRELOADED_SCREENS.length - failed}/${PRELOADED_SCREENS.length} screens in ${Math.round(performance.now() - started)} ms`);
    }

    /**
     * Applies settings changed in another window
     * @param e: StorageEvent event
     */
    function onStorageChanged(e: StorageEvent) {
        if (e.key === 'app_lang' && e.newValue && e.newValue !== $locale) locale.set(e.newValue);
    }

    onMount(() => {
        window.addEventListener('storage', onStorageChanged);
        return () => window.removeEventListener('storage', onStorageChanged);
    });

    // Controller navigation of this window, see `#lib/padNav.ts`. A page inside an overlay window gets the events from
    // the overlay page. Not in the stream windows: there the controller belongs to the streamed game
    onMount(() => {
        if (isEmbedded) return installFramePadNav();
    });
    onMount(() => {
        const label = getCurrentWindow().label;
        if (isEmbedded || isOverlayWindow || label === 'stream-viewer-window' || label === 'stream-self-view-window') return;
        let stop: (() => void) | null = null;
        let destroyed = false;
        void installPadNav().then((s) => {
            if (destroyed) s();
            else stop = s;
        });
        return () => {
            destroyed = true;
            stop?.();
        };
    });

    // After a login, or any navigation the library follows a changed server / user / storage folder at once
    afterNavigate(() => {
        if (!isOverlayWindow) void syncLibraryScope();
    });

    onMount(async () => {
        if (isOverlayWindow) {
            // The overlay page runs its own start-up, takes over the client's storage first
            try {
                await waitLocale();
            } catch {}
            ready = true;
            return;
        }
        if (!isEmbedded) startJankMonitor(getCurrentWindow().label);
        if (!isEmbedded) reportStorageRoot();
        try {
            await waitLocale();
        } catch (e) {
            console.error('Locale Wait Error:', e);
        }

        const activeServer = normalizeServerUrl(localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER);
        localStorage.setItem(ACTIVE_SERVER_KEY, activeServer);

        // The main window keeps the library in step with the disk and with logins on other servers
        if (isMainWindow && !isEmbedded) startLibraryWatch();
        // Notifications always appear in the main window, never in a sub window, set up also when nobody is logged
        // in yet: after a login made later, fresh install the in-game overlay otherwise got no answer to any
        // command and stayed invisible, and no notification appeared until a restart
        if (isMainWindow && !isEmbedded) void checkBackendVersion(activeServer);
        if (isMainWindow) {
            void setupNotificationListeners();
            void setupOverlayBridge();
            void setupGameInviteListeners();
            void setupSaveSyncListener();
        }

        const token = localStorage.getItem("authToken");
        const expiry = localStorage.getItem("authExpiry");

        // No token or an expired one counts as refused: the login page follows
        let session: SessionState = 'refused';
        if (token && expiry && Date.now() < parseInt(expiry, 10)) {
            session = await validateSession(activeServer, token);
        }

        // Server not reachable: the login stays, the pages show the connection error and work again on retry
        if (session === 'unreachable' && !isEmbedded) {
            await invoke('set_auth_credentials', {
                serverUrl: activeServer,
                jwtToken: token
            });
        }

        if (session === 'valid') {
            void refreshPermissions().then(() => loadClientPlugins({ passive: !isPluginMainWindow() })).catch(() => {});
            if (isPluginMainWindow()) void pluginNotifications.poll();
            // In an overlay window every command runs in the client, which is logged in already
            if (!isEmbedded) {
                await invoke('set_auth_credentials', {
                    serverUrl: activeServer,
                    jwtToken: token
                });
            }

            await hydrateLibrary();
            await downloadStore.hydrate();
            void decorateRestoredDownloads();

            // Only the main window reconnects, every window receives the event
            if (isMainWindow) {
                unlistenLanReconfigured = await listen<string>('fream://multiplayer-network-reconfigured', async (ev) => {
                    try {
                        const userId = await fetchCurrentUserId();
                        if (await reconnectReconfiguredLan(ev.payload, userId)) {
                            console.info('[Multiplayer] lobby subnet changed, reconnected with the new address');
                        }
                    } catch (e) {
                        console.error('[Multiplayer] reconnect after subnet change failed:', e);
                    }
                });
            }
        }

        // Main window: load the code, and styles of every screen while the spinner is shown, otherwise WebKit loads and
        // compiles a screen the first time it is opened, which froze the UI for a moment, e.g. the settings on a
        // handheld
        if (!isEmbedded && !isChatWindow && !isNotificationWindow && !isMultiplayerWindow) {
            await preloadScreens();
        }

        ready = true;

        // In the overlay, iframe the client owns the login: never log it out from here, e.g. the backend being
        // briefly unreachable would otherwise remove the client's token through the bridge
        if (session === 'refused' && !isEmbedded) {
            clearPermissions();
            clearClientPlugins();
            localStorage.removeItem("authToken");
            localStorage.removeItem("authExpiry");
            if (!isAuthPage && !isChatWindow && !isNotificationWindow) {
                goto('/screens/authentication');
            }
        }
    });

    /**
     * Which window a ui plugin runs in, fream.info.window
     * @return string
     */
    function pluginWindowKind(): string {
        if (isOverlayWindow) return 'overlay';
        if (isChatWindow) return 'chat';
        if (isNotificationWindow) return 'notification';
        if (isMultiplayerWindow) return 'multiplayer';
        if (isEmbedded) return 'embedded';
        return 'main';
    }

    /**
     * A ui plugin replaced the current page
     */
    $: pageOverride = $pageOverrides[routeId ?? ''];

    /**
     * Only the main window asks about plugins, downloads them and runs their background pages
     * @return boolean
     */
    function isPluginMainWindow(): boolean {
        return !isEmbedded && !isChatWindow && !isNotificationWindow && !isMultiplayerWindow && !isOverlayWindow;
    }

    onMount(() => {
        const onPluginToast = (e: Event) => {
            const d = (e as CustomEvent<{ name: string; title: string; body: string }>).detail;
            showToast(d.name, d.title, d.body, 'online', null);
        };
        window.addEventListener('fream:plugin-toast', onPluginToast);
        return () => window.removeEventListener('fream:plugin-toast', onPluginToast);
    });

    onMount(() => {
        const check = async () => {
            if (!localStorage.getItem('authToken') || isAuthPage) return;
            const result = await refreshPermissions();
            if (result === 'ok') void loadClientPlugins({ passive: !isPluginMainWindow() });
            if (result === 'ok' && isPluginMainWindow()) void pluginNotifications.poll();
            if (result === 'refused' && !isEmbedded) {
                localStorage.removeItem('authToken');
                localStorage.removeItem('authExpiry');
                clearPermissions();
                clearClientPlugins();
                goto('/screens/authentication');
            }
        };
        const timer = setInterval(check, 60_000);
        window.addEventListener('focus', check);
        return () => {
            clearInterval(timer);
            window.removeEventListener('focus', check);
        };
    });

    let unlistenOverlayInvoke: UnlistenFn | null = null;

    /**
     * Command call of an overlay
     */
    interface OverlayInvokeRequest {
        session: string;
        id: number;
        cmd: string;
        args: Record<string, unknown>;
    }

    /**
     * Storage written by the overlay itself, must not be echoed back to it
     */
    let applyingOverlayStorage = false;

    /**
     * Storage changes of the client, language, settings, login are mirrored to running overlays
     */
    function mirrorStorageToOverlays() {
        const proto = Storage.prototype as Storage & { __frMirrored?: boolean };
        if (proto.__frMirrored) return;
        const { setItem, removeItem } = proto;
        const notify = (key: string, value: string | null) => {
            if (applyingOverlayStorage) return;
            void emit('fream://storage-changed', { key, value }).catch(() => {});
        };
        proto.setItem = function (this: Storage, key: string, value: string) {
            const changed = this === window.localStorage && this.getItem(key) !== String(value);
            setItem.call(this, key, value);
            if (changed) notify(key, String(value));
        };
        proto.removeItem = function (this: Storage, key: string) {
            const changed = this === window.localStorage && this.getItem(key) !== null;
            removeItem.call(this, key);
            if (changed) notify(key, null);
        };
        proto.__frMirrored = true;
    }

    /**
     * The queue is sent to running overlays on every change, at most every 250 ms, progress ticks often
     */
    let unsubscribeQueueMirror: (() => void) | null = null;
    /**
     * Sends the queue to the overlays on change
     */
    function mirrorDownloadQueueToOverlays() {
        let timer: ReturnType<typeof setTimeout> | null = null;
        let latest: unknown = null;
        unsubscribeQueueMirror = downloadStore.subscribe((list) => {
            latest = list;
            if (timer) return;
            timer = setTimeout(() => {
                timer = null;
                void emit(DOWNLOAD_QUEUE_EVENT, latest).catch(() => {});
            }, 250);
        });
    }

    /**
     * Games with Fream's emulator build: their invite dialog and the invites they send themselves
     */
    /**
     * After a game ended: saves that could not be synchronised, error, conflict marked for later are worth a
     * notification, the player may already be elsewhere
     */
    async function setupSaveSyncListener() {
        unlistenGameInvites.push(
            await listen<{ gameId: string; phase: string; report: SyncReport }>('save-sync-report', async (e) => {
                if (e.payload.phase !== 'afterEnd') return;
                const problems = e.payload.report.entries.filter(
                    (r) => r.status.status === 'error' || r.status.status === 'invalid' || r.status.status === 'conflict'
                );
                if (problems.length === 0) return;
                if (!gamesCache.has(e.payload.gameId)) {
                    const games = await fetchAllGames().catch(() => []);
                    games.forEach((g) => gamesCache.set(g.id, g.title));
                }
                const title = gamesCache.get(e.payload.gameId) || $t('saves.title');
                const detail = problems.map((r) => `${r.entry.name}: ${statusText($t, r.status)}`).join(' · ');
                showToast(title, $t('saves.not_synced_toast'), detail, 'offline', null, {
                    onClick: () => goto(`/screens/library/game/${e.payload.gameId}`)
                });
            })
        );
    }

    /**
     * Listens for game invites
     */
    async function setupGameInviteListeners() {
        unlistenGameInvites.push(
            await listen<GameBridgeEvent>('fream://game-invite-dialog', (e) => {
                // With overlay the overlay shows the window, it gets the event as well
                if (!e.payload.overlay) void openGameInviteWindow(inviteWindowUrl(e.payload));
            }),
            await listen<GameBridgeEvent>('fream://game-invite-sent', (e) => {
                void forwardGameInvite(myUserId(), e.payload).catch((err) =>
                    console.error('[GameInvite] could not forward the invite of the game:', err)
                );
            })
        );
    }

    /**
     * Runs overlay commands in the client
     */
    async function setupOverlayBridge() {
        mirrorStorageToOverlays();
        mirrorDownloadQueueToOverlays();
        // The user's setting decides whether games start inside gamescope for the overlay
        void invoke('overlay_set_enabled', { enabled: localStorage.getItem(OVERLAY_ENABLED_KEY) !== 'false' }).catch(() => {});
        void invoke('overlay_set_hotkey', { hotkey: overlayHotkey() }).catch(() => {});
        void invoke('overlay_set_pad_hotkey', { hotkey: overlayPadHotkey() }).catch(() => {});
        void invoke('overlay_set_pad_exclusive', { enabled: overlayPadExclusive() }).catch(() => {});
        unlistenOverlayInvoke = await listen<OverlayInvokeRequest>('fream://overlay-invoke', async (event) => {
            const { session, id, cmd, args } = event.payload;
            let ok = true;
            let value: unknown = null;
            try {
                if (cmd === '__overlay_bootstrap') {
                    // The overlay takes over the client's storage, login, server, settings
                    value = Object.fromEntries(Object.keys(localStorage).map((k) => [k, localStorage.getItem(k)]));
                } else if (cmd === '__overlay_downloads') {
                    // The download queue lives only here: overlay pages run their actions on it
                    const { op, args: opArgs } = args as { op: OverlayDownloadOp; args: unknown[] };
                    value = await runOverlayDownloadOp(op, opArgs ?? []);
                } else if (cmd === '__overlay_storage') {
                    const { key, value: v } = args as { key: string; value: string | null };
                    applyingOverlayStorage = true;
                    try {
                        if (v === null) localStorage.removeItem(key);
                        else localStorage.setItem(key, v);
                    } finally {
                        applyingOverlayStorage = false;
                    }
                    // The client's own UI follows a language chosen in the overlay
                    if (key === 'app_lang' && v && v !== $locale) locale.set(v);
                    reloadDownloadSettings(key);
                } else {
                    value = await invoke(cmd, args);
                }
            } catch (e) {
                ok = false;
                value = e instanceof Error ? e.message : e;
            }
            invoke('overlay_bridge_reply', { session, id, ok, value: value ?? null }).catch((e) =>
                console.error('[Overlay] reply failed:', e)
            );
        });
    }

    onDestroy(() => {
        if (unlistenOverlayInvoke) unlistenOverlayInvoke();
        if (unsubscribeQueueMirror) unsubscribeQueueMirror();
        if (unlistenLanReconfigured) unlistenLanReconfigured();
        if (unlistenSystem) unlistenSystem();
        if (unlistenChat) unlistenChat();
        unlistenGameInvites.forEach((fn) => fn());
    });
</script>

{#if isNotificationWindow || isOverlayWindow}
    {#if !isOverlayWindow || ready}<slot />{/if}
{:else}
    <div class="app-root" class:embedded={isEmbedded}>
        {#if !isEmbedded}<Titlebar showMenu={false} />{/if}
        <UserHoverCardHost />
        <SaveConflictHost />
        <DialogHost />

        <div class="overlay-toast-wrapper">
            {#each toasts as toast (toast.id)}
                <ToastCard {toast} onclick={() => clickToast(toast)} />
            {/each}
        </div>

        {#if ready && versionMismatch}
            <VersionMismatchDialog
                    mismatch={versionMismatch.mismatch}
                    backendVersion={versionMismatch.backendVersion}
                    onClose={() => (versionMismatch = null)}
            />
        {/if}

        {#if ready}
            {#if isPluginMainWindow()}
                <PluginHost windowKind="main" />
                <PluginConsentDialog />
                <PluginDownloads />
            {:else}
                <PluginHost background={false} windowKind={pluginWindowKind()} />
            {/if}
            {#if showNavAndFooter}
                <Navbar />
            {/if}

            <main class="app-shell" class:no-padding={isChatWindow} class:with-footer={showNavAndFooter}>
                {#if pageOverride}
                    <PluginPageOverride pluginId={pageOverride.pluginId} mount={pageOverride.mount} />
                {:else}
                    <slot />
                {/if}
            </main>

            {#if showNavAndFooter}
                <div class="fream-footer" data-pad-region>
                    <div class="footer-left">
                        <div class="footer-left">
                            <button class="footer-btn" on:click={openMultiplayerWindow}>
                                {$t('nav.multiplayer')}
                            </button>
                        </div>
                    </div>
                    <div class="footer-center">
                        <a href="/screens/downloads" class="footer-download-btn">
                            <svg viewBox="0 0 24 24" class="download-icon">
                                <path d="M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z" fill="currentColor"/>
                            </svg>
                            {$t('downloads.manage')}
                            {#if activeDownloads.length > 0}
                                <span class="download-status-text">
                                    {activeDownloads[0].progress.toFixed(1)}%
                                </span>
                            {/if}
                        </a>
                    </div>

                    <div class="footer-right">
                        <PluginArea name="footer.end" />
                        {#if $can('chat.use') || $can('friends.use')}
                            <button class="footer-btn" on:click={() => openChatWindow()}>
                                {$t('nav.friends_chat')}
                            </button>
                        {/if}
                    </div>
                </div>
            {/if}
        {:else}
            <div class="boot-screen">
                <div class="spinner"></div>
            </div>
        {/if}
    </div>
{/if}