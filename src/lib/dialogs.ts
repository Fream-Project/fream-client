import { writable } from 'svelte/store';

/**
 * Central dialogs of a window instead of `alert()` and `confirm()`: shown by `DialogHost` with `ConfirmDialog`,
 * reachable with the controller, every call waits for the answer. Several requests are shown one after another
 */

/**
 * A question or a notice waiting for the user
 */
export interface DialogRequest {
    title: string;
    message: string;
    /**
     * Text of the confirm button, for a notice the text of its only button
     */
    confirmLabel: string;
    danger: boolean;
    /**
     * A notice has only one button and no "cancel"
     */
    notice: boolean;
    answer: (yes: boolean) => void;
}

/**
 * Open requests of this window, the first one is shown
 */
export const dialogQueue = writable<DialogRequest[]>([]);

/**
 * Helper Method: Queues a request and waits for its answer
 * @param request: Omit<DialogRequest, 'answer'>
 * @return Promise<boolean> true when confirmed
 */
function enqueue(request: Omit<DialogRequest, 'answer'>): Promise<boolean> {
    return new Promise((resolve) => {
        const entry: DialogRequest = {
            ...request,
            answer: (yes) => {
                dialogQueue.update((queue) => queue.filter((r) => r !== entry));
                resolve(yes);
            }
        };
        dialogQueue.update((queue) => [...queue, entry]);
    });
}

/**
 * Asks a question with "cancel" and one action
 * @param title: string heading
 * @param message: string question
 * @param confirmLabel: string text of the action button
 * @param danger: boolean red action button, e.g. for deleting
 * @return Promise<boolean> true when confirmed, false on cancel, Escape or B
 */
export function askConfirm(title: string, message: string, confirmLabel: string, danger = false): Promise<boolean> {
    return enqueue({ title, message, confirmLabel, danger, notice: false });
}

/**
 * Shows a notice, e.g. an error, with one button
 * @param title: string heading
 * @param message: string text
 * @param closeLabel: string text of the button
 * @return Promise<void> resolved when closed
 */
export async function showAlert(title: string, message: string, closeLabel: string): Promise<void> {
    await enqueue({ title, message, confirmLabel: closeLabel, danger: false, notice: true });
}
