/**
 * Notifications of plugins, PluginNotifier on the server, the server keeps them until a client confirms them, so a
 * user who was offline sees them at the next start, they arrive live as system message NOTIFICATION and are also
 * fetched with GET /api/notifications, start, regularly, when the window gets the focus, each one is shown once
 * per client and then confirmed, deleted on the server
 */
import { apiFetch, getActiveServer, getAuthToken } from '#lib/api.ts';
import type { PluginNotificationData } from './pluginNotificationFormat';

export { pickText, safeLink, parseNotification, type PluginNotificationData } from './pluginNotificationFormat';

/**
 * Open plugin notifications
 * @return Promise<PluginNotificationData[]> Notifications
 */
export function fetchPendingNotifications(): Promise<PluginNotificationData[]> {
    return apiFetch<PluginNotificationData[]>('/api/notifications');
}

/**
 * Confirms that the notification was shown, the server deletes it
 */
export async function confirmNotification(id: string): Promise<void> {
    const token = getAuthToken();
    await fetch(`${getActiveServer()}/api/notifications/${encodeURIComponent(id)}`, {
        method: 'DELETE',
        headers: token ? { Authorization: `Bearer ${token}` } : {}
    });
}

/**
 * Shows each notification once, ids already shown are skipped and confirms it. `show` displays one
 */
export function createNotificationShower(show: (n: PluginNotificationData) => void) {
    const shown = new Set<string>();
    let polling = false;

    /**
     * Shows a notification once
     * @param n: PluginNotificationData notification
     */
    function handle(n: PluginNotificationData) {
        if (shown.has(n.id)) return;
        shown.add(n.id);
        show(n);
        void confirmNotification(n.id).catch((e) => console.warn('[Notifications] confirm failed', e));
    }

    return {
        handle,
        /**
         * Fetches and shows the pending ones, errors, offline, logged out are ignored
         */
        async poll() {
            if (polling || !getAuthToken()) return;
            polling = true;
            try {
                for (const n of await fetchPendingNotifications()) handle(n);
            } catch (e) {
                console.debug('[Notifications] fetching failed', e);
            } finally {
                polling = false;
            }
        }
    };
}
