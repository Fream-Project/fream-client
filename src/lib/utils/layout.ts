import { ACCOUNT_REFUSED_KEY } from '#lib/stores/permissionStore.ts';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { WebviewWindow } from '@tauri-apps/api/webviewWindow';
import { emit } from '@tauri-apps/api/event';
import { isInOverlay, openOverlayPanel } from '#lib/overlaySettings.ts';
import { fetchAllGames } from '#lib/api.ts';
import { downloadStore } from '#lib/stores/downloadStore.ts';

/**
 * Lower case type without spaces
 * @param type: string type
 * @return string Normalized type
 */
export function normalizeType(type: string): string {
    if (!type) return '';
    return type.replace(/([a-z])([A-Z])/g, '$1_$2').toUpperCase();
}

/**
 * Result of the session check at start-up: refused means logged out, unreachable keeps the login for a later try
 */
export type SessionState = 'valid' | 'refused' | 'unreachable';

/**
 * Checks if the session token is still valid
 * @param activeServer: string server
 * @param token: string JWT
 * @return Promise<SessionState> valid, refused by the server (401 / 403) or server not reachable / failing
 */
export async function validateSession(activeServer: string, token: string): Promise<SessionState> {
    try {
        const res = await fetch(`${activeServer}/api/auth/validate`, {
            method: 'GET',
            headers: { 'Authorization': `Bearer ${token}` }
        });
        if (res.status === 403) {
            // Locked or without any role: the login screen says why
            const body = await res.json().catch(() => ({}));
            if (body?.error === 'ACCOUNT_LOCKED' || body?.error === 'NO_ROLE') {
                sessionStorage.setItem(ACCOUNT_REFUSED_KEY, body.error);
            }
        }
        if (res.ok) return 'valid';
        return res.status === 401 || res.status === 403 ? 'refused' : 'unreachable';
    } catch (err) {
        return 'unreachable';
    }
}

/**
 * Adds names and sizes to restored downloads
 */
export async function decorateRestoredDownloads() {
    try {
        const games = await fetchAllGames();
        downloadStore.decorate(
            Object.fromEntries(games.map(game => [
                game.id,
                { coverID: game.coverMediaId || game.coverID || null, bannerID: game.bannerMediaId || game.bannerID || null, title: game.title }
            ]))
        );
    } catch (err) {}
}

/**
 * Remembers which Fream window brought `label` to the front: the controller's Y closes that window and returns
 * there, see `closeWindowToOpener`. Shared by all windows through localStorage
 */
function rememberOpener(label: string) {
    try {
        localStorage.setItem(`${OPENER_KEY_PREFIX}${label}`, getCurrentWindow().label);
    } catch {}
}

const OPENER_KEY_PREFIX = 'fream_window_opener_';

/**
 * Closes this window and brings the window that opened it to the front, main window if it is gone
 */
export async function closeWindowToOpener() {
    const self = getCurrentWindow();
    let opener: string | null = null;
    try {
        opener = localStorage.getItem(`${OPENER_KEY_PREFIX}${self.label}`);
    } catch {}
    const target = (opener && opener !== self.label ? await WebviewWindow.getByLabel(opener) : null)
        ?? (await WebviewWindow.getByLabel('main'));
    if (target) {
        await target.unminimize().catch(() => {});
        await target.setFocus().catch(() => {});
    }
    await self.close();
}

/**
 * Opens, or focuses the chat window, with `chatId` that chat is shown
 */
export async function openChatWindow(chatId?: string) {
    // Inside the in-game overlay: its own chat window instead of a desktop window
    if (isInOverlay()) {
        openOverlayPanel('chat', { chatId });
        return;
    }
    rememberOpener('chat-window');
    const existingWindow = await WebviewWindow.getByLabel('chat-window');
    if (existingWindow) {
        if (chatId) await emit('fream://open-chat', chatId);
        await existingWindow.unminimize().catch(() => {});
        await existingWindow.setFocus();
        return;
    }
    new WebviewWindow('chat-window', {
        url: chatId ? `/screens/chat?chat=${encodeURIComponent(chatId)}` : '/screens/chat',
        width: 880, height: 620, minWidth: 600, minHeight: 400,
        resizable: true, focus: true, decorations: false
    });
}

/**
 * Invite window of a running game without in-game overlay, see /screens/game-invite
 */
export async function openGameInviteWindow(url: string) {
    const existing = await WebviewWindow.getByLabel('game-invite-window');
    if (existing) await existing.close();
    new WebviewWindow('game-invite-window', {
        url,
        width: 460, height: 560, minWidth: 360, minHeight: 320,
        resizable: true, focus: true, alwaysOnTop: true, decorations: false
    });
}

/**
 * Opens or focuses the multiplayer window
 */
export async function openMultiplayerWindow() {
    if (isInOverlay()) {
        openOverlayPanel('multiplayer');
        return;
    }
    rememberOpener('multiplayer-window');
    const existingWindow = await WebviewWindow.getByLabel('multiplayer-window');
    if (existingWindow) {
        await existingWindow.setFocus();
        return;
    }
    new WebviewWindow('multiplayer-window', {
        url: '/screens/multiplayer',
        width: 900, height: 650, minWidth: 600, minHeight: 450,
        resizable: true, focus: true, decorations: false
    });
}