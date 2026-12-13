import { writable } from 'svelte/store';

/**
 * Card to show and where
 */
export interface UserCardRequest {
    userId: string;
    /**
     * Bounding box of the hovered element, viewport coordinates
     */
    anchor: DOMRect;
}

export const userCardRequest = writable<UserCardRequest | null>(null);

const SHOW_DELAY_MS = 400;
const HIDE_DELAY_MS = 200;

let showTimer: ReturnType<typeof setTimeout> | undefined;
let hideTimer: ReturnType<typeof setTimeout> | undefined;

/**
 * Keeps the card open
 */
export function cancelUserCardHide() {
    clearTimeout(hideTimer);
}

/**
 * Hides the card shortly after the pointer left name and card, moving from the name onto the card is allowed
 */
export function scheduleUserCardHide() {
    clearTimeout(showTimer);
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => userCardRequest.set(null), HIDE_DELAY_MS);
}

/**
 * Action, shows the user card on hover
 * @param node: HTMLElement element
 * @param userId: string | null | undefined user id
 * @return Action object
 */
export function userCard(node: HTMLElement, userId: string | null | undefined) {
    let current = userId;

    /**
     * Helper Method: Shows the card after a delay
     */
    function enter() {
        if (!current) return;
        const id = current;
        clearTimeout(hideTimer);
        clearTimeout(showTimer);
        showTimer = setTimeout(() => userCardRequest.set({ userId: id, anchor: node.getBoundingClientRect() }), SHOW_DELAY_MS);
    }

    node.addEventListener('mouseenter', enter);
    node.addEventListener('mouseleave', scheduleUserCardHide);
    // A click, e.g. opening the profile should not leave the card behind
    node.addEventListener('mousedown', scheduleUserCardHide);

    return {
        update(next: string | null | undefined) {
            current = next;
        },
        destroy() {
            node.removeEventListener('mouseenter', enter);
            node.removeEventListener('mouseleave', scheduleUserCardHide);
            node.removeEventListener('mousedown', scheduleUserCardHide);
            scheduleUserCardHide();
        }
    };
}
