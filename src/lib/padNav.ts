/**
 * Controller navigation of Fream's windows
 *
 * Rust, `input/ui_nav.rs` reads the controllers natively and sends `fream://pad-nav` events to the focused Fream
 * window, here they move a focus over the page:
 *
 * - D-pad / left stick: to the nearest control in that direction, spatial navigation over the visible, clickable
 *   elements, whatever a dialog covers is not reachable
 * - A: activate, click, lists of a `<select>` step to the next option, text fields get the keyboard focus
 * - B: back, closes the open dialog or menu, otherwise the previous page
 * - Y, chat and multiplayer window: close the window, back to the Fream window it was opened from
 * - LB / RB: previous or next main section, LT / RT: scroll a page up or down
 * - Right stick: scroll. Left / right on a slider or selection list changes its value
 *
 * Elements are found generically, buttons, links, form fields, `[tabindex]`, `role="button"`, a clickable
 * element that is none of these needs `tabindex="0"`. `data-pad-skip` excludes an area, e.g. window buttons
 *
 * In the in-game overlay the overlay page gets the events and hands them to the window in front, its page runs
 * `installFramePadNav` and gets them as messages, see `routes/overlay/+page.svelte`
 */
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { closeWindowToOpener } from '#lib/utils/layout.ts';

/**
 * Windows that Y closes, side windows opened from another Fream window
 */
const CLOSABLE_WITH_Y = ['chat-window', 'multiplayer-window'];

type Dir = 'up' | 'down' | 'left' | 'right';
/**
 * Navigation event from the backend
 */
export type NavEvent =
    | { kind: 'move'; dir: Dir }
    | { kind: 'button'; button: 'a' | 'b' | 'x' | 'y' | 'l1' | 'r1' | 'l2' | 'r2' | 'start' | 'back' }
    | { kind: 'scroll'; x: number; y: number };

const CANDIDATES =
    'a[href], button, input:not([type="hidden"]), select, textarea, summary, [tabindex], [role="button"], ' +
    '[role="tab"], [role="menuitem"], [role="option"], [role="checkbox"], [role="switch"], [contenteditable="true"]';
const NATIVE = 'a[href], button, input, select, textarea, summary';
const FOCUS_CLASS = 'pad-focus';
const SMALL_CLASS = 'pad-focus-small';
/**
 * Right stick at full deflection: pixels per event, ~60 events/s
 */
const SCROLL_SPEED = 28;

let current: HTMLElement | null = null;
let suspended = 0;
/**
 * Text field the controller entered with A, B then only leaves the field
 */
let typingIn: HTMLElement | null = null;
/**
 * Page, path -> link, href that was opened from it: coming back, the focus starts on that link again
 */
const lastLinkByPage = new Map<string, string>();

/**
 * While something reads the controller itself, e.g. waiting for a button to bind, navigation pauses
 */
export function suspendPadNav(): () => void {
    suspended++;
    let done = false;
    return () => {
        if (!done) {
            done = true;
            suspended--;
        }
    };
}

// Candidates

/**
 * Helper Method: Rectangle of the window
 * @return DOMRect DOMRect
 */
function viewport(): DOMRect {
    return new DOMRect(0, 0, window.innerWidth, window.innerHeight);
}

/**
 * Helper Method: Rectangles overlap
 * @param a: DOMRect first
 * @param b: DOMRect second
 * @return boolean true if they overlap
 */
function intersects(a: DOMRect, b: DOMRect): boolean {
    return a.right > b.left && a.left < b.right && a.bottom > b.top && a.top < b.bottom;
}

/**
 * Helper Method: Element can get focus
 * @param el: HTMLElement element
 * @return boolean true if enabled and visible
 */
function isEnabledVisible(el: HTMLElement): boolean {
    if (el.closest('[data-pad-skip], [inert], [aria-hidden="true"]')) return false;
    if ((el as HTMLButtonElement).disabled) return false;
    if (el.getAttribute('tabindex') === '-1' && !el.matches(NATIVE)) return false;
    if (el.matches('input[type="file"]')) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) return false;
    const cs = getComputedStyle(el);
    if (cs.visibility === 'hidden' || cs.pointerEvents === 'none') return false;
    // Opacity is not inherited in the computed style: a control inside a faded-out panel, e.g. a card's hover overlay
    // is invisible although its own opacity is 1
    let opacity = 1;
    for (let e: Element | null = el; e && e !== document.body; e = e.parentElement) {
        opacity *= Number(getComputedStyle(e).opacity);
        if (opacity < 0.05) return false;
    }
    return true;
}

/**
 * Outermost `position: fixed` ancestor, a dialog, the navigation bar  or `null` for the page itself
 */
function layerOf(el: Element | null): Element | null {
    let layer: Element | null = null;
    for (let e = el; e && e !== document.body; e = e.parentElement) {
        if (getComputedStyle(e).position === 'fixed') layer = e;
    }
    return layer;
}

/**
 * Visible part of `el`, its box cut by the window and every clipping container
 * `null` when nothing is visible, it may still be reached by scrolling
 */
function visibleRect(el: HTMLElement): DOMRect | null {
    const r = el.getBoundingClientRect();
    let left = r.left, top = r.top, right = r.right, bottom = r.bottom;
    const vp = viewport();
    left = Math.max(left, vp.left); top = Math.max(top, vp.top);
    right = Math.min(right, vp.right); bottom = Math.min(bottom, vp.bottom);
    for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
        const cs = getComputedStyle(p);
        if (cs.overflowX === 'visible' && cs.overflowY === 'visible') continue;
        const pr = p.getBoundingClientRect();
        left = Math.max(left, pr.left); top = Math.max(top, pr.top);
        right = Math.min(right, pr.right); bottom = Math.min(bottom, pr.bottom);
    }
    return right - left >= 2 && bottom - top >= 2 ? new DOMRect(left, top, right - left, bottom - top) : null;
}

/**
 * Not covered by something else, a dialog, its backdrop, a fixed bar at a few points of its visible part `v`.
 */
function isOnTop(el: HTMLElement, v: DOMRect): boolean {
    const left = v.left, right = v.right, top = v.top, bottom = v.bottom;
    const points: [number, number][] = [
        [(left + right) / 2, (top + bottom) / 2],
        [left + Math.min(6, (right - left) / 2), top + Math.min(6, (bottom - top) / 2)],
        [right - Math.min(6, (right - left) / 2), bottom - Math.min(6, (bottom - top) / 2)]
    ];
    const free = points.map(([x, y]) => {
        const hit = document.elementFromPoint(x, y);
        return !!hit && (hit === el || el.contains(hit));
    });
    // The middle, or both corners: an element mostly under an open menu, one corner sticking out is covered
    return free[0] || (free[1] && free[2]);
}

/**
 * Everything the controller can reach, visible elements must not be covered, elements outside the viewport, reached
 * by scrolling only count in the same layer as `active`, a dialog's own list, or the page when no dialog is open
 */
function candidates(activeLayer: Element | null): HTMLElement[] {
    const out: HTMLElement[] = [];
    for (const found of document.querySelectorAll<HTMLElement>(CANDIDATES)) {
        const el = proxyFor(found);
        if (!el || out.includes(el) || !isEnabledVisible(el)) continue;
        const visible = visibleRect(el);
        if (visible) {
            if (isOnTop(el, visible)) out.push(el);
        } else if (layerOf(el) === activeLayer && !scrollParentsHide(el)) {
            out.push(el);
        }
    }
    return out;
}

/**
 * A styled switch / check box hides its `<input>` and shows a `<label>`: the label is the target, clicking it toggles
 * the input, everything else is its own target
 */
function proxyFor(el: HTMLElement): HTMLElement | null {
    if (el instanceof HTMLInputElement && (el.type === 'checkbox' || el.type === 'radio')) {
        const r = el.getBoundingClientRect();
        const hidden = r.width < 2 || r.height < 2 || Number(getComputedStyle(el).opacity) < 0.05;
        if (hidden) {
            if (el.disabled) return null;
            const label = el.closest('label') ?? (el.id ? document.querySelector<HTMLElement>(`label[for="${CSS.escape(el.id)}"]`) : null);
            return label;
        }
    }
    return el;
}

/**
 * An element clipped away by a NON-scrollable container, e.g. a collapsed menu can never be shown
 */
function scrollParentsHide(el: HTMLElement): boolean {
    const r = el.getBoundingClientRect();
    for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
        const cs = getComputedStyle(p);
        if (cs.overflow === 'visible' && cs.overflowX === 'visible' && cs.overflowY === 'visible') continue;
        // Inside a scrolling container it can be scrolled into view: what clips further out does not matter
        if (/(auto|scroll)/.test(cs.overflowY + cs.overflowX)) return false;
        if (!intersects(r, p.getBoundingClientRect())) return true;
    }
    return false;
}

/**
 * The layer navigation happens in: the open dialog in front, else the current element's layer
 */
function activeLayer(): Element | null {
    const vp = viewport();
    const center = document.elementFromPoint(vp.width / 2, vp.height / 2);
    const front = layerOf(center);
    if (front && coversMostOfViewport(front)) return front;
    return current && document.contains(current) ? layerOf(current) : null;
}

/**
 * Helper Method: Element fills most of the window
 * @param el: Element element
 * @return boolean true if it does
 */
function coversMostOfViewport(el: Element): boolean {
    const r = el.getBoundingClientRect();
    const vp = viewport();
    const w = Math.max(0, Math.min(r.right, vp.right) - Math.max(r.left, vp.left));
    const h = Math.max(0, Math.min(r.bottom, vp.bottom) - Math.max(r.top, vp.top));
    return w * h >= vp.width * vp.height * 0.5;
}

// Focus

/**
 * Helper Method: Moves the focus ring
 * @param el: HTMLElement | null element, null to clear
 */
function setCurrent(el: HTMLElement | null) {
    if (current && current !== el) current.classList.remove(FOCUS_CLASS, SMALL_CLASS);
    current = el;
    // Leaving a text field: it gives up the keyboard focus, typing would otherwise still go there
    const active = document.activeElement as HTMLElement | null;
    if (active && active !== el && isTextField(active)) active.blur();
    if (!el) return;
    el.classList.add(FOCUS_CLASS);
    // A ring inside a tiny element, slider track, small check box cannot be seen: draw it outside
    const r = el.getBoundingClientRect();
    el.classList.toggle(SMALL_CLASS, r.width < 16 || r.height < 16);
    // Text fields only get the keyboard focus on A, otherwise moving over them would open on-screen keyboards
    if (!isTextField(el)) el.focus({ preventScroll: true });
    el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

/**
 * Helper Method: Hides the focus ring
 */
function clearRing() {
    current?.classList.remove(FOCUS_CLASS, SMALL_CLASS);
}

/**
 * Helper Method: Element takes text
 * @param el: Element element
 * @return boolean true for inputs and text areas
 */
function isTextField(el: Element): boolean {
    if (el instanceof HTMLTextAreaElement) return true;
    if (el instanceof HTMLInputElement) {
        return !['button', 'submit', 'reset', 'checkbox', 'radio', 'range', 'color', 'file', 'image'].includes(el.type);
    }
    return (el as HTMLElement).isContentEditable;
}

/**
 * Still usable as the starting point: in the page, enabled, not covered
 */
function currentIsValid(layer: Element | null): boolean {
    if (!current || !document.contains(current) || !isEnabledVisible(current)) return false;
    if (layerOf(current) !== layer) return false;
    const visible = visibleRect(current);
    return !visible || isOnTop(current, visible);
}

/**
 * Where navigation starts when there is no valid current element: the link this page was left through, back from a
 * game page: that game's card, else the top-left-most visible control of the layer
 */
function entryPoint(list: HTMLElement[], layer: Element | null, near?: DOMRect): HTMLElement | null {
    const remembered = !near && layer === null ? lastLinkByPage.get(location.pathname) : undefined;
    if (remembered) {
        const link = list.find((el) => el instanceof HTMLAnchorElement && el.getAttribute('href') === remembered);
        if (link) return link;
    }
    const vp = viewport();
    const visible = list.filter((el) => visibleRect(el) && layerOf(el) === layer);
    // A new page: start in its content, `<main>`, not in the navigation bar above it
    const main = layer === null && !near ? document.querySelector('main') : null;
    const inMain = main ? visible.filter((el) => main.contains(el)) : [];
    const pool = inMain.length ? inMain : visible.length ? visible : list;
    let best: HTMLElement | null = null;
    let bestScore = Infinity;
    const ox = near ? Math.min(Math.max(near.left, 0), vp.width) : 0;
    const oy = near ? Math.min(Math.max(near.top, 0), vp.height) : 0;
    for (const el of pool) {
        const r = el.getBoundingClientRect();
        const score = Math.hypot(r.left - ox, (r.top - oy) * 1.5);
        if (score < bestScore) {
            bestScore = score;
            best = el;
        }
    }
    return best;
}

/**
 * Nearest candidate in `dir` from `from`, rects in viewport coordinates
 */
function pickInDirection(from: DOMRect, dir: Dir, rects: { el: HTMLElement; r: DOMRect }[]): HTMLElement | null {
    const vertical = dir === 'down' || dir === 'up';
    type Scored = { el: HTMLElement; score: number; major: number; farEdge: number };
    let bestIn: Scored | null = null;
    let bestOut: Scored | null = null;
    for (const { el, r } of rects) {
        let primary: number;
        let orth: number;
        let farEdge: number;
        if (vertical) {
            const tol = Math.min(from.height, r.height) * 0.3;
            primary = dir === 'down' ? r.top - from.bottom : from.top - r.bottom;
            if (primary < -tol) continue;
            if (dir === 'down' ? r.top + r.height / 2 <= from.top + from.height / 2 : r.top + r.height / 2 >= from.top + from.height / 2) continue;
            orth = Math.max(0, r.left - from.right, from.left - r.right);
            farEdge = dir === 'down' ? r.bottom - from.bottom : from.top - r.top;
        } else {
            const tol = Math.min(from.width, r.width) * 0.3;
            primary = dir === 'right' ? r.left - from.right : from.left - r.right;
            if (primary < -tol) continue;
            if (dir === 'right' ? r.left + r.width / 2 <= from.left + from.width / 2 : r.left + r.width / 2 >= from.left + from.width / 2) continue;
            orth = Math.max(0, r.top - from.bottom, from.top - r.bottom);
            farEdge = dir === 'right' ? r.right - from.right : from.left - r.left;
        }
        const centerOffset = vertical
            ? Math.abs((r.left + r.right) / 2 - (from.left + from.right) / 2)
            : Math.abs((r.top + r.bottom) / 2 - (from.top + from.bottom) / 2);
        // Android's focus search: the distance along the direction dominates, next row first, then the nearest
        // across it
        const major = Math.max(0, primary);
        const scored = { el, score: 13 * major * major + orth * orth + centerOffset * centerOffset * 0.1, major, farEdge };
        if (orth === 0) {
            if (!bestIn || scored.score < bestIn.score) bestIn = scored;
        } else if (!bestOut || scored.score < bestOut.score) {
            bestOut = scored;
        }
    }
    if (!bestIn || !bestOut) return (bestIn ?? bestOut)?.el ?? null;
    // Beam rule: an element in line wins, sideways always, the next control in the same row
    // up and down only while it is nearer than the far edge of the other one
    if (!vertical || bestIn.major < bestOut.farEdge) return bestIn.el;
    return bestIn.score <= bestOut.score ? bestIn.el : bestOut.el;
}

/**
 * Areas of a window: the navigation bar, the page, the footer, a dialog, moving stays inside the current area while
 * it has something in that direction, otherwise it enters the nearest area in that direction, from the navigation bar
 * "down" leads into the page, not to the footer that happens to be straight below
 */
const REGIONS = '[data-pad-region], [role="dialog"], nav, main, footer, header, aside';

/**
 * The outermost area around `el`, a `nav` inside the page, e.g. a pagination, belongs to the page
 */
function regionOf(el: Element): Element | null {
    let region: Element | null = null;
    for (let e: Element | null = el.closest(REGIONS); e; e = e.parentElement?.closest(REGIONS) ?? null) region = e;
    return region;
}

/**
 * How far `r` lies beyond `from` in `dir`, negative: not in that direction
 */
function ahead(from: DOMRect, r: DOMRect, dir: Dir): number {
    switch (dir) {
        case 'down': return r.top - from.top - from.height / 2;
        case 'up': return from.bottom - from.height / 2 - r.bottom;
        case 'right': return r.left - from.left - from.width / 2;
        case 'left': return from.right - from.width / 2 - r.right;
    }
}

/**
 * Helper Method: Best target in a direction
 * @param from: DOMRect current rectangle
 * @param dir: Dir direction
 * @param rects: { el: HTMLElement, r: DOMRect }[] candidates
 * @return HTMLElement | null Element, null if none
 */
function pickWithRegions(from: DOMRect, dir: Dir, rects: { el: HTMLElement; r: DOMRect }[]): HTMLElement | null {
    const own = current ? regionOf(current) : null;
    const inOwn = pickInDirection(from, dir, rects.filter((c) => regionOf(c.el) === own));
    if (inOwn) return inOwn;
    // Another area: the one with the nearest element in that direction, an area's own box can be larger than the
    // window, e.g. the scrolling page, so boxes are not compared, inside it, the first row in that direction
    const byRegion = new Map<Element | null, { el: HTMLElement; r: DOMRect }[]>();
    for (const c of rects) {
        const reg = regionOf(c.el);
        if (reg === own) continue;
        if (!byRegion.has(reg)) byRegion.set(reg, []);
        byRegion.get(reg)!.push(c);
    }
    let bestList: { el: HTMLElement; r: DOMRect }[] | null = null;
    let bestDist = Infinity;
    for (const list of byRegion.values()) {
        // Sideways only into an area at the same height, sidebar -> page, never diagonally, page -> nav bar
        const sideways = dir === 'left' || dir === 'right';
        const ahead_ = list.filter((c) => pickInDirection(from, dir, [c]) !== null
            && (!sideways || (c.r.bottom > from.top && c.r.top < from.bottom)));
        if (!ahead_.length) continue;
        const dist = Math.min(...ahead_.map((c) => ahead(from, c.r, dir)));
        if (dist < bestDist) {
            bestDist = dist;
            bestList = ahead_.filter((c) => ahead(from, c.r, dir) <= dist + ENTRY_ROW_BAND);
        }
    }
    return bestList ? nearestAcross(from, dir, bestList) : null;
}

/**
 * Elements this much further away than the nearest one still count as its row when entering an area
 */
const ENTRY_ROW_BAND = 40;

/**
 * Of `list`, one row ahead, the element closest across the direction of movement
 */
function nearestAcross(from: DOMRect, dir: Dir, list: { el: HTMLElement; r: DOMRect }[]): HTMLElement | null {
    const vertical = dir === 'up' || dir === 'down';
    const center = vertical ? (from.left + from.right) / 2 : (from.top + from.bottom) / 2;
    let best: HTMLElement | null = null;
    let bestD = Infinity;
    for (const { el, r } of list) {
        const d = vertical
            ? Math.max(0, r.left - center, center - r.right)
            : Math.max(0, r.top - center, center - r.bottom);
        if (d < bestD) {
            bestD = d;
            best = el;
        }
    }
    return best;
}

/**
 * Helper Method: Moves the focus
 * @param dir: Dir direction
 */
function move(dir: Dir) {
    const layer = activeLayer();
    const list = candidates(layer);
    if (!currentIsValid(layer)) {
        const lastRect = current && document.contains(current) ? current.getBoundingClientRect() : undefined;
        setCurrent(entryPoint(list, layer, lastRect));
        return;
    }
    // First press after using the mouse: only show where the controller focus is
    if (!current!.classList.contains(FOCUS_CLASS)) {
        setCurrent(current);
        return;
    }
    const from = current!.getBoundingClientRect();
    // Scrolled away from the current element: continue from what is visible near it
    if (!visibleRect(current!)) {
        setCurrent(entryPoint(list, layer, from));
        return;
    }
    const rects = list.filter((el) => el !== current && !el.contains(current!)).map((el) => ({ el, r: el.getBoundingClientRect() }));
    const next = pickWithRegions(from, dir, rects);
    if (next) setCurrent(next);
}

// Actions

/**
 * Helper Method: Changes a slider or select
 * @param el: HTMLElement element
 * @param delta: number steps
 * @return boolean true if changed
 */
function changeValue(el: HTMLElement, delta: number): boolean {
    if (el instanceof HTMLSelectElement) {
        const n = el.options.length;
        if (!n) return true;
        let i = el.selectedIndex;
        for (let step = 0; step < n; step++) {
            i = (i + delta + n) % n;
            if (!el.options[i].disabled) break;
        }
        el.selectedIndex = i;
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        return true;
    }
    if (el instanceof HTMLInputElement && el.type === 'range') {
        // At least 1/20 of the range per press, a slider with 1 % steps would take 100 presses
        const min = Number(el.min || 0), max = Number(el.max || 100);
        const step = Number(el.step) > 0 ? Number(el.step) : 1;
        const n = Math.max(1, Math.round((max - min) / 20 / step));
        for (let i = 0; i < n; i++) {
            if (delta > 0) el.stepUp(); else el.stepDown();
        }
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        return true;
    }
    return false;
}

/**
 * Helper Method: Clicks the focused element
 */
function activate() {
    const layer = activeLayer();
    if (!currentIsValid(layer)) {
        setCurrent(entryPoint(candidates(layer), layer));
        return;
    }
    const el = current!;
    // After using the mouse the ring is hidden: A first shows it, it never clicks something unseen
    if (!el.classList.contains(FOCUS_CLASS)) {
        setCurrent(el);
        return;
    }
    if (el instanceof HTMLSelectElement) {
        changeValue(el, 1);
        return;
    }
    if (isTextField(el)) {
        el.focus();
        typingIn = el;
        return;
    }
    if (el instanceof HTMLAnchorElement && el.getAttribute('href')) lastLinkByPage.set(location.pathname, el.getAttribute('href')!);
    el.click();
}

/**
 * Helper Method: Element that scrolls
 * @return Element Scroll container
 */
function scrollContainer(): Element {
    for (let p: Element | null = current; p && p !== document.body; p = p.parentElement) {
        const cs = getComputedStyle(p);
        if (/(auto|scroll)/.test(cs.overflowY) && p.scrollHeight > p.clientHeight + 1) return p;
    }
    // The page area of the window, `main.app-shell` scrolls, not the document
    const shell = document.querySelector('main.app-shell');
    if (shell && shell.scrollHeight > shell.clientHeight + 1) return shell;
    return document.scrollingElement ?? document.documentElement;
}

/**
 * Helper Method: Scrolls the page
 * @param x: number x pixels
 * @param y: number y pixels
 */
function scrollBy(x: number, y: number) {
    scrollContainer().scrollBy({ left: x, top: y });
}

/**
 * Helper Method: Waits one frame
 */
function nextFrame(): Promise<void> {
    return new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r())));
}

/**
 * Something reachable changed, a dialog or menu closed
 */
function signature(): string {
    const layer = activeLayer();
    return `${layer ? layer.className : 'page'}|${candidates(layer).length}`;
}

/**
 * SvelteKit's history index of the first page of this document, B never goes back past it. The index starts at a
 * timestamp, not at 0, so only the difference to the first page says whether there is a previous page
 */
let firstHistoryIndex: number | null = null;

/**
 * Helper Method: SvelteKit's history index of the current page
 * @return number | null index or null outside SvelteKit's history
 */
function historyIndex(): number | null {
    const index = (history.state as Record<string, unknown> | null)?.['sveltekit:history'];
    return typeof index === 'number' ? index : null;
}

/**
 * Helper Method: Remembers the first page of this document, called when the navigation starts
 */
function rememberFirstPage() {
    if (firstHistoryIndex === null) firstHistoryIndex = historyIndex();
}

/**
 * Helper Method: Closes the top layer or goes back
 * @return Promise<boolean> false if there was nothing to close and no page to go back to
 */
async function back(): Promise<boolean> {
    const active = document.activeElement as HTMLElement | null;
    if (active && isTextField(active)) {
        active.blur();
        // Entered with A: B only leaves the field, focused by the page itself, a dialog's search field: B goes on
        // and closes the dialog at once
        if (active === typingIn) {
            typingIn = null;
            return true;
        }
    }
    const before = signature();
    // Escape: dialogs and menus that listen for it close
    const target = active && active !== document.body ? active : document;
    // Bubbles up to document and window, dispatched once: two Escapes could close two nested dialogs
    target.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true, cancelable: true }));
    await nextFrame();
    if (signature() !== before) return true;

    // A dialog in front: click its backdrop, what a click next to the dialog does
    const vp = viewport();
    const front = layerOf(document.elementFromPoint(vp.width / 2, vp.height / 2));
    if (front && coversMostOfViewport(front)) {
        front.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, view: window }));
        await nextFrame();
        if (signature() !== before) return true;
    }

    // An open menu closes on a click somewhere else
    document.body.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, view: window }));
    await nextFrame();
    if (signature() !== before) return true;

    // The previous page, not past the first page of this window
    const index = historyIndex();
    if (index !== null && firstHistoryIndex !== null && index > firstHistoryIndex) {
        history.back();
        return true;
    }
    return false;
}

/**
 * LB / RB: previous / next section of the navigation bar
 */
function switchSection(delta: number) {
    const links = Array.from(document.querySelectorAll<HTMLAnchorElement>('nav.navbar a.main-link'));
    if (!links.length) return;
    const at = links.findIndex((l) => l.classList.contains('active'));
    const next = links[at < 0 ? 0 : Math.min(links.length - 1, Math.max(0, at + delta))];
    if (next && next !== links[at]) {
        next.click();
        setCurrent(null);
    }
}

/**
 * Handles a navigation event in this document, the overlay page calls it for its own controls
 * @param event: NavEvent event
 * @param onNothingBack: () => void called when B had nothing to close and no page to go back to
 */
export function handlePadNav(event: NavEvent, onNothingBack?: () => void) {
    if (suspended > 0) return;
    switch (event.kind) {
        case 'move':
            if ((event.dir === 'left' || event.dir === 'right') && current && document.contains(current) && current.classList.contains(FOCUS_CLASS)) {
                if (changeValue(current, event.dir === 'right' ? 1 : -1)) return;
            }
            move(event.dir);
            break;
        case 'scroll':
            scrollBy(event.x * SCROLL_SPEED, event.y * SCROLL_SPEED);
            break;
        case 'button':
            switch (event.button) {
                case 'a': activate(); break;
                case 'b':
                    void back().then((done) => {
                        if (!done) onNothingBack?.();
                    });
                    break;
                case 'y':
                    if (CLOSABLE_WITH_Y.includes(getCurrentWebviewWindow().label)) void closeWindowToOpener();
                    break;
                case 'l1': switchSection(-1); break;
                case 'r1': switchSection(1); break;
                case 'l2': scrollBy(0, -scrollContainer().clientHeight * 0.8); break;
                case 'r2': scrollBy(0, scrollContainer().clientHeight * 0.8); break;
            }
            break;
    }
}

/**
 * Starts controller navigation for this window, returns the function that stops it
 */
export async function installPadNav(): Promise<() => void> {
    rememberFirstPage();
    const win = getCurrentWebviewWindow();
    const unlisten: UnlistenFn = await win.listen<NavEvent>('fream://pad-nav', (e) => handlePadNav(e.payload));
    /**
     * Hides the ring when the mouse is used
     */
    const onPointer = () => clearRing();
    window.addEventListener('pointermove', onPointer, { passive: true });
    window.addEventListener('pointerdown', onPointer, { passive: true });
    await invoke('ui_nav_register', { enabled: true }).catch(() => {});
    return () => {
        unlisten();
        window.removeEventListener('pointermove', onPointer);
        window.removeEventListener('pointerdown', onPointer);
        clearRing();
        void invoke('ui_nav_register', { enabled: false }).catch(() => {});
    };
}

/**
 * The element with the controller focus, null while the ring is hidden, e.g. after using the mouse
 * @return HTMLElement | null
 */
export function padNavFocus(): HTMLElement | null {
    return current && document.contains(current) && current.classList.contains(FOCUS_CLASS) ? current : null;
}

/**
 * Puts the controller focus on an element, or hides it with null
 * @param el: HTMLElement | null
 */
export function setPadNavFocus(el: HTMLElement | null) {
    if (el) setCurrent(el);
    else clearRing();
}

/**
 * Message of the overlay page to the page of a window: a navigation event, or `blur` when the window loses the
 * controller
 */
export type FramePadMessage = { type: 'fream-pad-nav'; event: NavEvent } | { type: 'fream-pad-nav-blur' };
/**
 * Message of a window's page to the overlay page: B had nothing to close, the controller goes back to the overlay
 */
export const FRAME_PAD_EXIT = 'fream-pad-nav-exit';

/**
 * Controller navigation for a page inside an overlay window: the events come from the overlay page, returns the
 * function that stops it
 */
export function installFramePadNav(): () => void {
    rememberFirstPage();
    const onMessage = (e: MessageEvent) => {
        if (e.source !== window.parent || e.origin !== location.origin) return;
        const data = e.data as FramePadMessage | null;
        if (data?.type === 'fream-pad-nav') {
            handlePadNav(data.event, () => window.parent.postMessage({ type: FRAME_PAD_EXIT }, location.origin));
        } else if (data?.type === 'fream-pad-nav-blur') {
            clearRing();
        }
    };
    const onPointer = () => clearRing();
    window.addEventListener('message', onMessage);
    window.addEventListener('pointermove', onPointer, { passive: true });
    window.addEventListener('pointerdown', onPointer, { passive: true });
    return () => {
        window.removeEventListener('message', onMessage);
        window.removeEventListener('pointermove', onPointer);
        window.removeEventListener('pointerdown', onPointer);
        clearRing();
    };
}
