/**
 * Looping a streamed video WITHOUT the `loop` attribute
 *
 * WebKitGTK implements `loop` with a non-flushing segment seek that it sends right after the start. On a video
 * streamed over HTTP that seek gets stuck at the source, the source thread waits for space in GStreamer's full
 * download queue, which only drains at playback speed and holds the pipeline's state lock meanwhile, every `pause()`
 * / removing the element / leaving the page then blocks the UI thread until the file is loaded: the whole client
 * froze for 30-40 s when leaving a profile with a long background video, measured on the PC, WebKitGTK 2.54,
 * GStreamer 1.28, 84 s MP4 with sound, streamed from the backend:
 *   `loop` attribute: pause() 31 s  |  this action instead: pause() 0-1 ms, gap at the loop point 4-6 ms
 * Ordinary, flushing seeks, e.g. from the controls, are not affected
 *
 * Use `use:loopVideo` instead of `loop`.
 */
export function loopVideo(video: HTMLVideoElement) {
    /**
     * Helper Method: Jumps to the start and plays
     */
    const restart = () => {
        video.currentTime = 0;
        void video.play().catch(() => {});
    };
    video.addEventListener('ended', restart);
    return {
        destroy() {
            video.removeEventListener('ended', restart);
        }
    };
}

/**
 * Stops a media element for good when Svelte removes it, page change, other background, closed hover card
 *
 * WebKitGTK does not stop a removed <video>: its GStreamer pipeline keeps playing, sound included until the
 * element is garbage collected, which can take arbitrarily long, an unmuted profile background kept playing after
 * leaving the profile, and opening the profile again started a second one on top, pausing, muting and dropping the
 * source tears the pipeline down and also ends the running download
 *
 * Use `use:releaseMedia` on every <video> / <audio> that can be removed while playing
 */
export function releaseMedia(media: HTMLMediaElement) {
    return {
        destroy() {
            media.pause();
            media.muted = true;
            media.removeAttribute('src');
            media.load();
        }
    };
}
