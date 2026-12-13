/**
 * Notification of a plugin
 */
export interface PluginNotificationData {
    id: string;
    pluginId: string;
    title: Record<string, string>;
    text: Record<string, string>;
    link: string | null;
    createdAt: string;
}

/**
 * The text in the language of the client, also its base language, de-DE -> de, else English, else the first one
 */
export function pickText(texts: Record<string, string> | null | undefined, locale: string | null | undefined): string {
    if (!texts) return '';
    const lang = String(locale || '').toLowerCase();
    const base = lang.split('-')[0];
    const keys = Object.keys(texts);
    const exact = keys.find((k) => k.toLowerCase() === lang) ?? keys.find((k) => k.toLowerCase() === base);
    if (exact && texts[exact]) return texts[exact];
    if (texts.en) return texts.en;
    const first = keys.find((k) => texts[k]);
    return first ? texts[first] : '';
}

/**
 * A link of a notification the client may open: a page below /screens/.
 */
export function safeLink(link: string | null | undefined): string | null {
    if (!link || !link.startsWith('/screens/') || link.includes('..') || link.includes('//')) return null;
    return link;
}

/**
 * Parses the payload of a NOTIFICATION system message, null if it is not one
 */
export function parseNotification(payload: unknown): PluginNotificationData | null {
    let data = payload;
    if (typeof data === 'string') {
        try {
            data = JSON.parse(data);
        } catch {
            return null;
        }
    }
    const n = data as PluginNotificationData | null;
    if (!n || typeof n.id !== 'string' || !n.title || typeof n.title !== 'object') return null;
    return { ...n, text: n.text ?? {}, link: n.link ?? null };
}
