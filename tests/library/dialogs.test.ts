import { test } from 'node:test';
import assert from 'node:assert/strict';
import { get } from 'svelte/store';
import { askConfirm, dialogQueue, showAlert } from '../../src/lib/dialogs.ts';

test('a question waits for its answer and leaves the queue', async () => {
    const answer = askConfirm('Title', 'Really?', 'Yes', true);
    const [request] = get(dialogQueue);
    assert.equal(request.message, 'Really?');
    assert.equal(request.danger, true);
    assert.equal(request.notice, false);
    request.answer(true);
    assert.equal(await answer, true);
    assert.equal(get(dialogQueue).length, 0);
});

test('several requests are shown one after another, a notice has one button', async () => {
    const first = askConfirm('A', 'first', 'Ok');
    const second = showAlert('B', 'second', 'Close');
    assert.deepEqual(get(dialogQueue).map((r) => r.message), ['first', 'second']);
    get(dialogQueue)[0].answer(false);
    assert.equal(await first, false);
    const [notice] = get(dialogQueue);
    assert.equal(notice.notice, true);
    notice.answer(true);
    await second;
    assert.equal(get(dialogQueue).length, 0);
});
