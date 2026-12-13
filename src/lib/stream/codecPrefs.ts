/**
 * Video codec for Remote Play, chosen on the watching device, applied when a session starts
 * `h264` = default, much better picture per bit, `jpeg`, MJPEG = fallback for devices that can't decode H.264
 */
export type StreamCodec = 'jpeg' | 'h264';

const STORAGE_KEY = 'fream_stream_codec_v1';

/**
 * Saved codec
 * @return StreamCodec Codec
 */
export function loadStreamCodec(): StreamCodec {
    try {
        return localStorage.getItem(STORAGE_KEY) === 'jpeg' ? 'jpeg' : 'h264';
    } catch {
        return 'h264';
    }
}

/**
 * Saves the codec
 * @param codec: StreamCodec codec
 */
export function saveStreamCodec(codec: StreamCodec) {
    try {
        localStorage.setItem(STORAGE_KEY, codec);
    } catch {}
}

/**
 * Picture settings of the stream viewer, quality, chroma, max, frame rate, resolution cap
 */
export const PICTURE_PREFS_KEY = 'fream_stream_picture_v2';
/**
 * Max frames per second, 0 = unlimited
 */
export const FPS_LEVELS = [30, 60, 90, 120, 144, 0];

/**
 * Max frame rate chosen on this device, 0 = unlimited, a new Remote Play session renders the game at it
 */
export function loadMaxFpsPref(): number {
    try {
        const p = JSON.parse(localStorage.getItem(PICTURE_PREFS_KEY) || '{}');
        return FPS_LEVELS.includes(p?.maxFps) ? p.maxFps : 60;
    } catch {
        return 60;
    }
}

/**
 * Set once H.264 decoding actually failed on this device, cleared when the user picks H.264 again
 */
const H264_FAILED_KEY = 'fream_h264_decode_failed_v1';

/**
 * Whether this device can decode the H.264 stream: WebCodecs is available and decoding has not failed here
 * before. Deliberately NO `VideoDecoder.isConfigSupported` query: in WebKitGTK it blocked the whole page for
 * seconds the first time per window, handheld: freeze when the settings / stream menu opened the first time
 * A real decode failure is detected by the stream viewer instead, `markH264DecodeFailed`.
 */
export function canDecodeH264(): boolean {
    if (typeof VideoDecoder === 'undefined' || typeof EncodedVideoChunk === 'undefined') return false;
    try {
        return localStorage.getItem(H264_FAILED_KEY) !== '1';
    } catch {
        return true;
    }
}

/**
 * The stream viewer could not decode H.264 here: new sessions use MJPEG
 */
export function markH264DecodeFailed() {
    try {
        localStorage.setItem(H264_FAILED_KEY, '1');
    } catch {}
}

/**
 * The user picked H.264 explicitly: try it again
 */
export function clearH264DecodeFailed() {
    try {
        localStorage.removeItem(H264_FAILED_KEY);
    } catch {}
}

/**
 * Codec to request for a new session: the preference, but MJPEG if H.264 can't be decoded here
 */
export function codecForNewSession(): StreamCodec {
    if (loadStreamCodec() !== 'h264') return 'jpeg';
    return canDecodeH264() ? 'h264' : 'jpeg';
}
