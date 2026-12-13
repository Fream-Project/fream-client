// Viewer harness: the real StreamClientSession, src/lib/stream/streamClient.ts in WebKitGTK, fed by a local
// WebSocket that replays a capture run. Scenario steps are driven from viewer_replay.py through `window.harness`.
import { get } from 'svelte/store';
import { StreamClientSession } from '#lib/stream/streamClient.ts';

const w = window as any;
w.__logs = [];
const canvas = document.getElementById('c') as HTMLCanvasElement;
const img = document.getElementById('i') as HTMLImageElement;
let session: StreamClientSession;

let lastLuma = -1;
/**
 * Helper Method: Average brightness of the canvas
 * @return number 0 to 255
 */
function luma(): number {
    // MJPEG: while the next image is still loading, the element keeps showing the previous one
    if (get(session.renderCodec) !== 'h264' && !img.complete) return lastLuma;
    const c = document.createElement('canvas');
    c.width = 160; c.height = 90;
    const ctx = c.getContext('2d')!;
    const codec = get(session.renderCodec);
    ctx.drawImage(codec === 'h264' ? canvas : img, 0, 0, 160, 90);
    const d = ctx.getImageData(0, 0, 160, 90).data;
    let max = 0;
    for (let i = 0; i < d.length; i += 4) max = Math.max(max, d[i], d[i + 1], d[i + 2]);
    lastLuma = max;
    return max;
}

w.harness = {
    /**
     * Starts a viewer session
     * @param port: number frame port
     * @param peer: string host
     * @param remotePlay: boolean remote play mode
     */
    start(port: number, peer: string, remotePlay: boolean) {
        session = new StreamClientSession(peer, port, (l) => w.__logs.push({ at: performance.now(), line: l }), remotePlay);
        session.attachCanvas(canvas);
        session.activeBlobUrl.subscribe((u) => { if (u) img.src = u; });
        img.onload = () => session.onFrameRendered(img);
        session.start();
        w.session = session;
    },
    /**
     * State of the session for the test
     * @return State object
     */
    state() {
        return {
            hasRemoteFrame: get(session.hasRemoteFrame),
            codec: get(session.renderCodec),
            h264Failed: get(session.h264Failed),
            h264Unusable: get(session.h264Unusable),
            telemetry: get(session.telemetry),
            shownBrightest: get(session.hasRemoteFrame) ? luma() : -1,
            sharing: get(session.sharingInputs),
            effective: session.effective(),
        };
    },
    setPermissions(p: { controller: boolean; keyboard: boolean; mouse: boolean }) { session.setPermissions(p); },
    toggleLocal(kind: 'controller' | 'keyboard' | 'mouse') { return session.toggleLocal(kind); },
    shareInputs() { if (!get(session.sharingInputs)) session.toggleInputSharing(); },
    press(code: string) { if (session.effective().captureKeyboard) session.heldKeys.add(code); },
    release(code: string) { session.heldKeys.delete(code); },
    move(dx: number) { if (session.effective().captureMouse) session.pendingMouseDx += dx; },
    stop() { session.stop(); },
};
w.__ready = true;
