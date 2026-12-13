import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BlackWatchdog, SHOWN_BLACK_MAX } from '../../src/lib/stream/blackWatchdog.ts';

/**
 * Helper Method: Black picture
 * @return Luma 0
 */
const BLACK = () => 0;
/**
 * Helper Method: Visible picture
 * @return Luma 180
 */
const VISIBLE = () => 180;

/**
 * Feeds frames every 16 ms for `ms`, returns the recovery steps with their times
 */
function run(w: BlackWatchdog, from: number, ms: number, hostBlack: boolean, measure: () => number | null) {
    const steps: [number, string][] = [];
    for (let t = from; t < from + ms; t += 16) {
        const s = w.onFrameShown(t, hostBlack, measure);
        if (s) steps.push([t, s]);
    }
    return steps;
}

test('a visible picture never triggers anything', () => {
    const w = new BlackWatchdog();
    assert.deepEqual(run(w, 0, 60_000, false, VISIBLE), []);
});

test('a black source (loading screen, fade) never triggers anything', () => {
    const w = new BlackWatchdog();
    assert.deepEqual(run(w, 0, 60_000, true, BLACK), []);
});

test('black here while the host has a picture: decoder restart after ~1.5 s, then software, then MJPEG', () => {
    const w = new BlackWatchdog();
    const steps = run(w, 0, 30_000, false, BLACK);
    assert.deepEqual(steps.map(s => s[1]), ['restart-decoder', 'software-decoder', 'codec-fallback']);
    assert.ok(steps[0][0] >= 1500 && steps[0][0] <= 2000, `first step at ${steps[0][0]}`);
    assert.ok(steps[2][0] - steps[1][0] >= 6000, 'software decoding gets its time');
    assert.equal(w.stepsTaken, 3);
});

test('recovery stops as soon as the picture is back', () => {
    const w = new BlackWatchdog();
    const first = run(w, 0, 2500, false, BLACK);
    assert.deepEqual(first.map(s => s[1]), ['restart-decoder']);
    assert.deepEqual(run(w, 2500, 60_000, false, VISIBLE), []);
    assert.equal(w.stepsTaken, 1);
});

test('short black flashes (a few frames) do not count', () => {
    const w = new BlackWatchdog();
    let t = 0;
    const steps: string[] = [];
    for (let i = 0; i < 200; i++) {
        // 1 s visible, 0.9 s black: never 4 black samples in a row at 400 ms spacing
        for (const [len, m] of [[1000, VISIBLE], [900, BLACK]] as const) {
            steps.push(...run(w, t, len, false, m).map(s => s[1]));
            t += len;
        }
    }
    assert.deepEqual(steps, []);
});

test('the host flag resets the count: black because the source turned black is fine', () => {
    const w = new BlackWatchdog();
    assert.deepEqual(run(w, 0, 1000, false, BLACK), []);
    assert.deepEqual(run(w, 1000, 5000, true, BLACK), []);
    assert.deepEqual(run(w, 6000, 1000, false, BLACK), []);
});

test('a device already decoding in software goes from restart straight to MJPEG', () => {
    const w = new BlackWatchdog({}, true);
    assert.deepEqual(run(w, 0, 30_000, false, BLACK).map(s => s[1]), ['restart-decoder', 'codec-fallback']);
});

test('unreadable canvas is ignored', () => {
    const w = new BlackWatchdog();
    assert.deepEqual(run(w, 0, 30_000, false, () => null), []);
});

test('measuring is lazy: at most every 400 ms', () => {
    const w = new BlackWatchdog();
    let calls = 0;
    run(w, 0, 10_000, false, () => { calls++; return 200; });
    assert.ok(calls >= 24 && calls <= 26, `${calls} samples in 10 s`);
});

test('threshold: dark but visible pictures are not black', () => {
    const w = new BlackWatchdog();
    assert.deepEqual(run(w, 0, 30_000, false, () => SHOWN_BLACK_MAX + 1), []);
    const b = new BlackWatchdog();
    assert.equal(run(b, 0, 2000, false, () => SHOWN_BLACK_MAX).length, 1);
});

test('a static black picture (one frame per second) is recognised after ~2 s', () => {
    const w = new BlackWatchdog();
    const steps: [number, string][] = [];
    for (let t = 0; t < 4000; t += 1000) {
        const st = w.onFrameShown(t, false, BLACK);
        if (st) steps.push([t, st]);
    }
    assert.deepEqual(steps, [[2000, 'restart-decoder']]);
});

test('every step needs its own black period', () => {
    const w = new BlackWatchdog();
    const steps = run(w, 0, 3000, false, BLACK);
    assert.equal(steps.length, 1, 'restart at ~1.5 s, the software step not before ~3 s');
    assert.ok(steps[0][0] >= 1500);
});

test('a frozen decoder walks the same ladder, one step per 3 s at most', () => {
    const w = new BlackWatchdog();
    const steps: [number, string][] = [];
    for (let t = 0; t <= 20_000; t += 1000) {
        const st = w.onStall(t);
        if (st) steps.push([t, st]);
    }
    assert.deepEqual(steps.map(s => s[1]), ['restart-decoder', 'software-decoder', 'codec-fallback']);
    assert.ok(steps[1][0] - steps[0][0] >= 3000 && steps[2][0] - steps[1][0] >= 6000, JSON.stringify(steps));
});

test('black detection and stall detection share one ladder', () => {
    const w = new BlackWatchdog();
    assert.deepEqual(run(w, 0, 1700, false, BLACK).map(s => s[1]), ['restart-decoder']);
    assert.equal(w.onStall(2000), null, 'the restart gets its time');
    assert.equal(w.onStall(5000), 'software-decoder');
});
