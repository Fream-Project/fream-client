import { ACTIVE_SERVER_KEY, DEFAULT_SERVER } from '#lib/tauri/scope.ts';
import { getAuthorizedMediaUrl } from '#lib/media.ts';

/**
 * Chat with its members
 */
export interface Chat {
    id: string;
    chattersIds: string[];
    /**
     * Server time of the newest message, LocalDateTime string, comparable as text, null without messages
     */
    lastMessageAt?: string | null;
}

/**
 * Newest message first, chats without messages last
 * @param chats: Chat[]
 * @return Chat[]
 */
export function sortChatsByActivity(chats: Chat[]): Chat[] {
    return [...chats].sort((a, b) => (b.lastMessageAt ?? '').localeCompare(a.lastMessageAt ?? ''));
}

/**
 * Text or media message
 */
export interface DataMessage {
    senderId: string;
    timestamp: string;
    content?: string | null;
    mediaId?: string | null;
    mimeType?: string | null;
    type?: 'DATA';
}

/**
 * Message the server writes
 */
export interface SystemMessage {
    systemMessageType: 'USER_LEFT' | string;
    senderId: string;
    timestamp: string;
    type?: 'SYSTEM';
}

export type MessageContent = DataMessage | SystemMessage;

/**
 * Message as the server sends it
 */
export interface RawMessage {
    id: string;
    chatIds?: string[];
    message: MessageContent;
}

/**
 * GIF search result
 */
export interface GifResult {
    id: string;
    title: string;
    url: string;
    previewUrl: string;
    width: number;
    height: number;
}

/**
 * Helper Method: JWT header of the user
 * @return Record<string, string> Header map
 */
function getAuthHeaders(): Record<string, string> {
    const token = localStorage.getItem('authToken') || '';
    return {
        'Authorization': `Bearer ${token}`
    };
}

/**
 * Helper Method: Server URL of the user
 * @return string URL
 */
function getServerUrl(): string {
    return (localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER).replace(/\/$/, '');
}

/**
 * Chats of the user
 * @return Promise<Chat[]> Chats
 */
export async function fetchUserChats(): Promise<Chat[]> {
    const res = await fetch(`${getServerUrl()}/api/messaging/chat`, {
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to fetch chats: ${res.status}`);
    return res.json();
}

/**
 * Creates a chat
 * @param targetUserIds: string[] members
 * @return Promise<string> Chat id
 */
export async function createChat(targetUserIds: string[]): Promise<string> {
    const params = new URLSearchParams();
    targetUserIds.forEach(id => params.append('targetUserId', id));

    const res = await fetch(`${getServerUrl()}/api/messaging/chat/create?${params.toString()}`, {
        method: 'POST',
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to create chat: ${res.status}`);
    return res.json();
}

/**
 * Messages of a chat
 * @param chatId: string chat id
 * @return Promise<RawMessage[]> Messages
 */
export async function fetchChatMessages(chatId: string): Promise<RawMessage[]> {
    const res = await fetch(`${getServerUrl()}/api/messaging/chat/${chatId}/messages`, {
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to fetch chat messages: ${res.status}`);
    return res.json();
}

/**
 * Sends a text or a file
 * @param chatId: string chat id
 * @param content: string | null text
 * @param file: File | null file to send
 * @return Promise<RawMessage> Stored message
 */
export async function sendMessage(
    chatId: string,
    content?: string | null,
    file?: File | null
): Promise<RawMessage> {
    const formData = new FormData();
    formData.append('chatId', chatId);

    if (content && content.trim()) {
        formData.append('content', content.trim());
    }
    if (file) {
        formData.append('file', file);
    }

    const res = await fetch(`${getServerUrl()}/api/messaging/send`, {
        method: 'POST',
        headers: getAuthHeaders(),
        body: formData
    });

    if (!res.ok) {
        let errorMessage = 'Fehler beim Senden der Nachricht.';
        try {
            const errorData = await res.json();
            if (errorData && errorData.message) {
                errorMessage = errorData.message;
            }
        } catch {
            if (res.status === 413) {
                errorMessage = 'Die Datei überschreitet die maximal erlaubte Dateigröße.';
            }
        }
        throw new Error(errorMessage);
    }

    return res.json();
}

/**
 * Leaves a chat
 * @param chatId: string chat id
 */
export async function leaveChat(chatId: string): Promise<void> {
    const res = await fetch(`${getServerUrl()}/api/messaging/chat/${chatId}/leave`, {
        method: 'DELETE',
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to leave chat: ${res.status}`);
}

/**
 * Searches GIFs
 * @param query: string search text, trending without
 * @return Promise<GifResult[]> Results
 */
export async function searchGifs(query?: string): Promise<GifResult[]> {
    const queryParam = query && query.trim() ? `?q=${encodeURIComponent(query.trim())}` : '';
    const res = await fetch(`${getServerUrl()}/api/messaging/gifs/search${queryParam}`, {
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to search GIFs: ${res.status}`);
    return res.json();
}

const textCache = new Map<string, string>();
/**
 * Text of a text file message
 * @param mediaId: string media id
 * @return Promise<string> Text
 */
export async function fetchTextMediaContent(mediaId: string): Promise<string> {
    if (textCache.has(mediaId)) {
        return textCache.get(mediaId)!;
    }

    const url = getAuthorizedMediaUrl(mediaId);
    const res = await fetch(url);

    if (!res.ok) return '';

    const text = await res.text();
    textCache.set(mediaId, text);
    return text;
}