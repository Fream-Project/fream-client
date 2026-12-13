// Run: npm run test:stream, node --test, TypeScript via type stripping
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { effectiveInputs, anyForwarded, viewerHotkey, sanitizePermissions, ALL_INPUTS, NO_INPUTS, type InputGateState } from '../../src/lib/stream/inputGate.ts';

const base: InputGateState = {
    active: true,
    permissions: ALL_INPUTS,
    local: ALL_INPUTS,
    prefs: { keyboard: true, mouse: true },
    kbmControllerSlot: -1,
};
/**
 * Helper Method: Gate state with defaults
 * @param o: Partial<InputGateState> changed fields
 * @return InputGateState State
 */
const st = (o: Partial<InputGateState>): InputGateState => ({ ...base, ...o });

test('everything allowed and switched on: everything forwarded and captured', () => {
    const e = effectiveInputs(base);
    assert.deepEqual(e, { controller: true, keyboard: true, mouse: true, kbmController: false, captureKeyboard: true, captureMouse: true });
});

test('host accepts only controllers: mouse and keyboard are never captured (the reported mouse bug)', () => {
    const e = effectiveInputs(st({ permissions: { controller: true, keyboard: false, mouse: false } }));
    assert.equal(e.controller, true);
    assert.equal(e.keyboard, false);
    assert.equal(e.mouse, false);
    assert.equal(e.captureMouse, false, 'no pointer lock');
    assert.equal(e.captureKeyboard, false, 'keys stay with the page / desktop');
});

test('nothing announced yet (no state packet): nothing captured', () => {
    const e = effectiveInputs(st({ permissions: NO_INPUTS }));
    assert.equal(anyForwarded(e), false);
    assert.equal(e.captureMouse || e.captureKeyboard, false);
});

test('inactive (sharing off, menu open, dialog open): nothing at all', () => {
    const e = effectiveInputs(st({ active: false }));
    assert.equal(anyForwarded(e) || e.captureKeyboard || e.captureMouse || e.kbmController, false);
});

test('local switches turn off each device alone', () => {
    for (const k of ['controller', 'keyboard', 'mouse'] as const) {
        const e = effectiveInputs(st({ local: { ...ALL_INPUTS, [k]: false } }));
        assert.equal(e[k], false, k);
        for (const other of ['controller', 'keyboard', 'mouse'] as const) if (other !== k) assert.equal(e[other], true, `${k} off keeps ${other}`);
    }
    assert.equal(effectiveInputs(st({ local: { ...ALL_INPUTS, mouse: false } })).captureMouse, false);
    assert.equal(effectiveInputs(st({ local: { ...ALL_INPUTS, keyboard: false } })).captureKeyboard, false);
});

test('saved preferences still apply', () => {
    const e = effectiveInputs(st({ prefs: { keyboard: false, mouse: true } }));
    assert.equal(e.keyboard, false);
    assert.equal(e.captureKeyboard, false);
    assert.equal(e.mouse, true);
});

test('keyboard + mouse as a controller needs controller permission, not keyboard permission', () => {
    const onlyPads = { controller: true, keyboard: false, mouse: false };
    const e = effectiveInputs(st({ permissions: onlyPads, kbmControllerSlot: 1 }));
    assert.equal(e.kbmController, true);
    assert.equal(e.keyboard, false, 'not sent as keyboard');
    assert.equal(e.captureKeyboard, true, 'keys are captured for the controller');
    assert.equal(e.captureMouse, true);
    const noPads = effectiveInputs(st({ permissions: { controller: false, keyboard: true, mouse: true }, kbmControllerSlot: 1 }));
    assert.equal(noPads.kbmController, false);
});

test('keyboard + mouse controller respects the local keyboard / mouse switches', () => {
    const onlyPads = { controller: true, keyboard: false, mouse: false };
    const noMouse = effectiveInputs(st({ permissions: onlyPads, kbmControllerSlot: 0, local: { ...ALL_INPUTS, mouse: false } }));
    assert.equal(noMouse.captureMouse, false, 'mouse released by Ctrl+Alt+M');
    assert.equal(noMouse.captureKeyboard, true);
    const neither = effectiveInputs(st({ permissions: onlyPads, kbmControllerSlot: 0, local: { controller: true, keyboard: false, mouse: false } }));
    assert.equal(neither.kbmController, false);
    assert.equal(neither.captureKeyboard || neither.captureMouse, false);
    const ctrlOff = effectiveInputs(st({ permissions: onlyPads, kbmControllerSlot: 0, local: { ...ALL_INPUTS, controller: false } }));
    assert.equal(ctrlOff.kbmController, false);
    assert.equal(ctrlOff.captureKeyboard || ctrlOff.captureMouse, false);
});

test('every combination: capture implies forwarding (nothing is grabbed without a reason)', () => {
    const bools = [false, true];
    for (const active of bools) for (const pc of bools) for (const pk of bools) for (const pm of bools)
        for (const lc of bools) for (const lk of bools) for (const lm of bools)
            for (const fk of bools) for (const fm of bools) for (const slot of [-1, 0]) {
                const e = effectiveInputs({ active, permissions: { controller: pc, keyboard: pk, mouse: pm }, local: { controller: lc, keyboard: lk, mouse: lm }, prefs: { keyboard: fk, mouse: fm }, kbmControllerSlot: slot });
                if (e.captureMouse) assert.ok(e.mouse || e.kbmController);
                if (e.captureKeyboard) assert.ok(e.keyboard || e.kbmController);
                if (e.mouse) assert.ok(active && pm && lm && fm);
                if (e.keyboard) assert.ok(active && pk && lk && fk);
                if (e.controller) assert.ok(active && pc && lc);
                if (!active) assert.equal(anyForwarded(e) || e.captureMouse || e.captureKeyboard, false);
            }
});

/**
 * Helper Method: Keyboard event
 * @param code: string key code
 * @param mods: Partial modifier keys
 * @return Event
 */
const key = (code: string, mods: Partial<{ ctrlKey: boolean; altKey: boolean; shiftKey: boolean; metaKey: boolean }> = {}) =>
    ({ code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...mods });

test('hotkeys', () => {
    assert.equal(viewerHotkey(key('KeyM', { ctrlKey: true, altKey: true })), 'mouse');
    assert.equal(viewerHotkey(key('KeyK', { ctrlKey: true, altKey: true })), 'keyboard');
    assert.equal(viewerHotkey(key('KeyC', { ctrlKey: true, altKey: true })), 'controller');
    assert.equal(viewerHotkey(key('KeyM', { ctrlKey: true, shiftKey: true })), 'menu');
});

test('hotkeys do not fire for game key combinations', () => {
    for (const k of [
        key('KeyM'), key('KeyM', { altKey: true }), key('KeyC', { ctrlKey: true }), key('KeyK', { altKey: true }),
        key('KeyM', { ctrlKey: true, altKey: true, shiftKey: true }), key('KeyM', { ctrlKey: true, altKey: true, metaKey: true }),
        key('Enter', { altKey: true }), key('Tab', { altKey: true }), key('KeyX', { ctrlKey: true, altKey: true }),
    ]) assert.equal(viewerHotkey(k), null, JSON.stringify(k));
});

test('permissions from Rust are sanitised', () => {
    assert.deepEqual(sanitizePermissions({ controller: true, keyboard: 'yes', mouse: 1 }), { controller: true, keyboard: false, mouse: false });
    assert.deepEqual(sanitizePermissions(null), NO_INPUTS);
    assert.deepEqual(sanitizePermissions(undefined), NO_INPUTS);
});
