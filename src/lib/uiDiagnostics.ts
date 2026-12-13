import { invoke } from '@tauri-apps/api/core';

/**
 * Writes a line to the UI log
 * @param line: string text
 */
export function uiLog(line: string) {
    console.info(line);
    // The in-game overlay page, own process writes into the client's log over its bridge
    const inOverlayMainFrame = location.pathname.startsWith('/overlay') && window.top === window;
    const call = inOverlayMainFrame
        ? invoke('overlay_forward_invoke', { cmd: 'ui_log', args: { line } })
        : invoke('ui_log', { line });
    call.catch(() => {});
}

const TICK_MS = 50;
const REPORT_ABOVE_MS = 250;
let monitorStarted = false;

/**
 * Reports every time the UI thread could not run for more than REPORT_ABOVE_MS, a timer tick came that much too late,
 * with the screen and the number of video elements at that moment
 */
export function startJankMonitor(windowName: string) {
    if (monitorStarted) return;
    monitorStarted = true;
    let last = performance.now();
    setInterval(() => {
        const now = performance.now();
        const blocked = now - last - TICK_MS;
        last = now;
        if (blocked > REPORT_ABOVE_MS) {
            uiLog(`[jank] ${windowName}: UI blocked ${Math.round(blocked)} ms on ${location.pathname}`
                + ` (videos on page: ${document.querySelectorAll('video').length})`);
        }
    }, TICK_MS);
}
