import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseNotification, pickText, safeLink } from '../../src/lib/pluginNotificationFormat.ts';

test('text in the language of the client, its base language, English, then the first one', () => {
    const t = { de: 'Hallo', en: 'Hello', 'pt-BR': 'Olá' };
    assert.equal(pickText(t, 'de'), 'Hallo');
    assert.equal(pickText(t, 'de-AT'), 'Hallo');
    assert.equal(pickText(t, 'pt-BR'), 'Olá');
    assert.equal(pickText(t, 'fr'), 'Hello');
    assert.equal(pickText({ es: 'Hola' }, 'fr'), 'Hola');
    assert.equal(pickText({ de: '' , en: 'Hello' }, 'de'), 'Hello', 'an empty text counts as missing');
    assert.equal(pickText(null, 'de'), '');
});

test('only pages of the client are opened', () => {
    assert.equal(safeLink('/screens/catalog/game/1'), '/screens/catalog/game/1');
    for (const bad of [null, '', 'https://example.org', '/api/x', '/screens/../api', '/screens//x', 'javascript:alert(1)']) {
        assert.equal(safeLink(bad), null, String(bad));
    }
});

test('payload of a NOTIFICATION system message', () => {
    const n = { id: 'a', pluginId: 'p', title: { en: 'T' }, text: { en: 'X' }, link: null, createdAt: '2026-11-23T10:00:00Z' };
    assert.deepEqual(parseNotification(JSON.stringify(n)), n);
    assert.deepEqual(parseNotification({ ...n, text: undefined, link: undefined }), { ...n, text: {}, link: null });
    assert.equal(parseNotification('not json'), null);
    assert.equal(parseNotification({ id: 'a' }), null, 'no title');
    assert.equal(parseNotification(null), null);
});
