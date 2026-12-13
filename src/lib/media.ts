import { getActiveServer, getAuthToken } from './api';

/**
 * Answer of a media upload
 */
export interface MediaUploadResponse {
    mediaId: string;
    originalFilename: string;
    category: string;
}

/**
 * Data of a media file
 */
export interface MediaInfo {
    id: string;
    originalFilename: string;
    mimeType: string;
    sizeBytes: number;
    category: string;
    mediaType: string;
    uploadDateTime: string;
}

/**
 * Generates an authenticated media URL using JWT query param for HTML tags like <img> or <video>
 */
export function getAuthorizedMediaUrl(mediaId: string | null | undefined, fallbackUrl: string = ''): string {
    if (!mediaId) return fallbackUrl;
    if (mediaId.startsWith('http://') || mediaId.startsWith('https://')) return mediaId;

    const server = getActiveServer();
    const token = getAuthToken();
    const baseUrl = `${server}/api/media/${mediaId}`;

    return token ? `${baseUrl}?token=${encodeURIComponent(token)}` : baseUrl;
}

/**
 * Uploads a media file
 * @param file: File file
 * @param category: string media category
 * @return Promise<MediaUploadResponse> Upload answer
 */
export async function uploadMedia(file: File, category: string): Promise<MediaUploadResponse> {
    const server = getActiveServer();
    const token = getAuthToken();

    const formData = new FormData();
    formData.append('file', file);
    formData.append('category', category);

    const res = await fetch(`${server}/api/media/upload`, {
        method: 'POST',
        headers: {
            ...(token ? { 'Authorization': `Bearer ${token}` } : {})
        },
        body: formData
    });

    if (!res.ok) {
        const errText = await res.text();
        console.error("Media upload failed:", errText);
        throw new Error(errText || `Upload failed with status ${res.status}`);
    }

    return await res.json();
}

/**
 * Data of a media file
 * @param mediaId: string media id
 * @return Promise<MediaInfo> Media info
 */
export async function fetchMediaInfo(mediaId: string): Promise<MediaInfo> {
    const server = getActiveServer();
    const token = getAuthToken();

    const res = await fetch(`${server}/api/media/${mediaId}/info`, {
        method: 'GET',
        headers: {
            'Content-Type': 'application/json',
            ...(token ? { 'Authorization': `Bearer ${token}` } : {})
        }
    });

    if (!res.ok) {
        console.error("Failed to fetch media info:", mediaId);
        throw new Error(`HTTP Error: ${res.status}`);
    }

    return await res.json();
}