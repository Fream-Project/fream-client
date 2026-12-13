import { writable } from 'svelte/store';
import { launchGame } from '#lib/tauri/library.ts';
import {
    ensureLocalDevice,
    onRemoteDeviceCommand,
    sendRemoteDeviceCommand,
    type RemoteDeviceCommand
} from '#lib/api/devices.ts';
import type { EntrySyncResult, LaunchError, LaunchInfo, SaveResolution } from '#lib/types.ts';

/**
 * Save conflicts at the game start: Rust refuses the launch, `saveConflict` when an entry changed locally and in the
 * cloud, the player decides per entry, keep local / take the cloud's / start without sync where they sit: the dialog
 * of this window, `SaveConflictHost` in the root layout, or for Remote Play the viewer's dialog, asked over device
 * commands, the launch is then repeated with the decisions
 */

/**
 * Decisions by entry name, or `null` = do not start
 */
export type SaveDecisions = Record<string, SaveResolution> | null;

export type AskSaveDecisions = (conflicts: EntrySyncResult[]) => Promise<SaveDecisions>;

/**
 * The dialog request of this window
 */
export interface SaveConflictRequest {
    gameTitle: string;
    conflicts: EntrySyncResult[];
    /**
     * Asked for the player of another device, Remote Play viewer
     */
    remote: boolean;
    answer: (decisions: SaveDecisions) => void;
}

export const saveConflictRequest = writable<SaveConflictRequest | null>(null);

/**
 * Opens the dialog of this window and waits for the player
 */
export function askInThisWindow(gameTitle: string, remote = false): AskSaveDecisions {
    return (conflicts) =>
        new Promise((resolve) => {
            saveConflictRequest.set({
                gameTitle,
                conflicts,
                remote,
                answer: (decisions) => {
                    saveConflictRequest.set(null);
                    resolve(decisions);
                }
            });
        });
}

/**
 * The player decided not to start
 */
export class LaunchCancelled extends Error {
    constructor() {
        super('launch cancelled at save conflict');
    }
}

/**
 * Helper Method: Launch error is a save conflict
 * @param error: unknown error
 * @return error is Extract true for a save conflict
 */
function isSaveConflict(error: unknown): error is Extract<LaunchError, { reason: 'saveConflict' }> {
    return typeof error === 'object' && error !== null && (error as LaunchError).reason === 'saveConflict';
}

/**
 * Starts a game and asks `ask` about save conflicts, then starts again with the decisions. Rejects with
 * `LaunchCancelled` if the player does not want to start, otherwise like `launchGame`.
 */
export async function launchWithSaveDecisions(
    gameId: string,
    owningGameId: string,
    jwt: string,
    ask: AskSaveDecisions,
    extraLaunchArgs: string | null = null
): Promise<LaunchInfo> {
    let decisions: Record<string, SaveResolution> = {};
    // A second conflict can only come from a change between asking and starting: ask once more, then give up
    for (let attempt = 0; attempt < 3; attempt++) {
        try {
            return await launchGame(gameId, owningGameId, jwt, extraLaunchArgs, attempt === 0 ? null : decisions);
        } catch (error) {
            if (!isSaveConflict(error) || attempt === 2) throw error;
            const answer = await ask(error.conflicts);
            if (!answer) throw new LaunchCancelled();
            decisions = { ...decisions, ...answer };
        }
    }
    throw new LaunchCancelled();
}


/**
 * How long the host waits for the viewer's answer before starting without sync
 */
export const REMOTE_ANSWER_TIMEOUT_MS = 120_000;

/**
 * Conflict sent to another device
 */
export interface SaveConflictPayload {
    requestId: string;
    gameId: string;
    gameTitle: string;
    conflicts: EntrySyncResult[];
}

/**
 * Answer of the other device
 */
export interface SaveConflictAnswerPayload {
    requestId: string;
    /**
     * `null`: the viewer does not want to start
     */
    decisions: SaveDecisions;
}

const pendingRemote = new Map<string, (decisions: SaveDecisions) => void>();
let remoteHandlersInstalled = false;

/**
 * Helper Method: Payload of a device command
 * @param cmd: RemoteDeviceCommand command
 * @return T | null Payload, null if invalid
 */
function parsePayload<T>(cmd: RemoteDeviceCommand): T | null {
    try {
        return cmd.payload ? (JSON.parse(cmd.payload) as T) : null;
    } catch {
        return null;
    }
}

/**
 * Host side: asks the viewer `viewerDeviceId`. No answer within `REMOTE_ANSWER_TIMEOUT_MS`, or the command cannot be
 * sent: every entry "start without sync", so nothing is lost and the conflicts stay marked
 */
export function askRemoteViewer(viewerDeviceId: string, gameId: string, gameTitle: string): AskSaveDecisions {
    installRemoteSaveConflictHandlers();
    return async (conflicts) => {
        const skipAll: SaveDecisions = Object.fromEntries(conflicts.map((c) => [c.entry.name, 'skip' as SaveResolution]));
        const requestId = crypto.randomUUID();
        const answered = new Promise<SaveDecisions>((resolve) => {
            pendingRemote.set(requestId, resolve);
            setTimeout(() => {
                if (pendingRemote.delete(requestId)) {
                    console.warn(`[SaveConflict] no answer from viewer ${viewerDeviceId}, starting without sync`);
                    resolve(skipAll);
                }
            }, REMOTE_ANSWER_TIMEOUT_MS);
        });
        const payload: SaveConflictPayload = { requestId, gameId, gameTitle, conflicts };
        try {
            await sendRemoteDeviceCommand({
                targetDeviceId: viewerDeviceId,
                type: 'SAVE_CONFLICT',
                gameId,
                payload: JSON.stringify(payload)
            });
        } catch (e) {
            console.warn('[SaveConflict] cannot ask the viewer:', e);
            pendingRemote.delete(requestId);
            return skipAll;
        }
        return answered;
    };
}

/**
 * Both sides of the Remote Play question, installed once per window that handles device commands: the viewer
 * shows the dialog and answers, the host resolves its waiting request
 */
export function installRemoteSaveConflictHandlers() {
    if (remoteHandlersInstalled) return;
    remoteHandlersInstalled = true;
    onRemoteDeviceCommand((cmd) => {
        if (cmd.type === 'SAVE_CONFLICT_ANSWER') {
            const answer = parsePayload<SaveConflictAnswerPayload>(cmd);
            const resolve = answer ? pendingRemote.get(answer.requestId) : undefined;
            if (answer && resolve) {
                pendingRemote.delete(answer.requestId);
                resolve(answer.decisions);
            }
        } else if (cmd.type === 'SAVE_CONFLICT') {
            const request = parsePayload<SaveConflictPayload>(cmd);
            if (!request) return;
            void askInThisWindow(request.gameTitle, true)(request.conflicts).then(async (decisions) => {
                await ensureLocalDevice();
                const answer: SaveConflictAnswerPayload = { requestId: request.requestId, decisions };
                await sendRemoteDeviceCommand({
                    targetDeviceId: cmd.sourceDeviceId,
                    type: 'SAVE_CONFLICT_ANSWER',
                    gameId: request.gameId,
                    payload: JSON.stringify(answer)
                }).catch((e) => console.warn('[SaveConflict] cannot answer the host:', e));
            });
        }
    });
}
