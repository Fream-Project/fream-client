/**
 * Detects an H.264 picture that stays black on this device although the host's picture is not black, and
 * says what to try next
 *
 * The host marks every frame whose source picture is black, capture helper flag 0x20. A black canvas while
 * the host says "not black" means the picture got lost on this device, decoder, drawing, never the content
 * Recovery goes step by step, each step only after the previous one did not help:
 * 1. `restart-decoder`: new decoder + keyframe,
 * 2. `software-decoder`: decode without hardware acceleration, remembered on this device,
 * 3. `codec-fallback`: ask the host for MJPEG, decoded by the image path, works everywhere
 *
 * Pure module, no DOM, the caller measures the canvas lazily, `measure` is only called when a sample is due. Tested
 * in `tests/stream/blackWatchdog.test.ts`.
 */

export type RecoveryStep = 'restart-decoder' | 'software-decoder' | 'codec-fallback';

/**
 * Brightest sampled colour channel, 0..255 at or below which the shown picture counts as black
 */
export const SHOWN_BLACK_MAX = 10;

/**
 * Limits of the black picture check
 */
export interface BlackWatchdogOptions {
    /**
     * Time between two samples of the shown picture
     */
    sampleEveryMs: number;
    /**
     * How long the shown picture must stay black, while the host's picture is not before a recovery step, time
     * based, not a number of frames: a static source only sends one frame per second
     */
    blackMs: number;
    /**
     * Extra time the software decoder gets before the codec fallback
     */
    fallbackAfterMs: number;
}

export const DEFAULT_WATCHDOG: BlackWatchdogOptions = { sampleEveryMs: 400, blackMs: 1500, fallbackAfterMs: 6000 };

const STEPS: RecoveryStep[] = ['restart-decoder', 'software-decoder', 'codec-fallback'];

/**
 * Detects a black picture and picks recovery steps
 */
export class BlackWatchdog {
    private opts: BlackWatchdogOptions;
    private lastSample = -Infinity;
    private blackCount = 0;
    /**
     * Time of the first black sample of the current black period, null = picture visible
     */
    private blackSince: number | null = null;
    /**
     * Steps taken so far, 0..3
     */
    private step = 0;
    private lastStepAt = -Infinity;
    /**
     * This device decodes in software already: after a restart the next step is the codec fallback
     */
    private skipSoftware: boolean;

    constructor(opts: Partial<BlackWatchdogOptions> = {}, alreadySoftware = false) {
        this.opts = { ...DEFAULT_WATCHDOG, ...opts };
        this.skipSoftware = alreadySoftware;
    }

    /**
     * Steps taken so far, for logs and tests
     */
    get stepsTaken(): number {
        return this.step;
    }

    /**
     * A frame was shown. `hostBlack`: the host marked its source picture black. `measure` returns the brightest
     * colour channel of the shown picture, or null if it cannot be read, returns the recovery step to take now
     */
    onFrameShown(now: number, hostBlack: boolean, measure: () => number | null): RecoveryStep | null {
        if (now - this.lastSample < this.opts.sampleEveryMs) return null;
        this.lastSample = now;
        if (hostBlack) {
            this.resetBlack();
            return null;
        }
        const brightest = measure();
        if (brightest === null) return null;
        if (brightest > SHOWN_BLACK_MAX) {
            this.resetBlack();
            return null;
        }
        if (this.blackSince === null) this.blackSince = now;
        this.blackCount++;
        // At least two samples, so one unlucky sample never decides
        if (this.blackCount < 2 || now - this.blackSince < this.opts.blackMs) return null;
        this.resetBlack();
        return this.nextStep(now);
    }

    /**
     * The decoder gets frames but shows none, a frozen picture, black if it never showed one, same recovery
     * ladder, a step only after the previous one had time to work, twice `blackMs`.
     */
    onStall(now: number): RecoveryStep | null {
        if (now - this.lastStepAt < this.opts.blackMs * 2) return null;
        this.resetBlack();
        return this.nextStep(now);
    }

    /**
     * Helper Method: Next recovery step if due
     */
    private nextStep(now: number): RecoveryStep | null {
        let next = this.step;
        if (next === 1 && this.skipSoftware) next = 2;
        if (next >= STEPS.length) return null;
        if (STEPS[next] === 'codec-fallback' && now - this.lastStepAt < this.opts.fallbackAfterMs) return null;
        this.step = next + 1;
        this.lastStepAt = now;
        return STEPS[next];
    }

    /**
     * Helper Method: Forgets the black time
     */
    private resetBlack() {
        this.blackCount = 0;
        this.blackSince = null;
    }
}
