import { test } from 'node:test';
import assert from 'node:assert/strict';
import { hostOsName, matchesPlatforms, platformOptions } from '../../src/lib/platformFilter.ts';

/**
 * Helper Method: Game with a platform
 * @param id: string game id
 * @param platformId: string | null platform id
 * @param platformName: string | null platform name
 * @return Game
 */
const game = (id: string, platformId: string | null, platformName: string | null) =>
    ({ id, platformId, platformName }) as any;

test('the platforms of a list come from its games, once each, sorted by name', () => {
    const games = [game('a', 'co', 'Console'), game('b', 'win', 'Windows'), game('c', 'co', 'Console'), game('d', null, null),
        game('e', 'x', 'arcade')];
    assert.deepEqual(platformOptions(games), [
        { id: 'x', name: 'arcade' }, { id: 'co', name: 'Console' }, { id: 'win', name: 'Windows' }]);
});

test('nothing chosen shows every game, otherwise only games of a chosen platform', () => {
    assert.equal(matchesPlatforms(game('a', null, null), []), true);
    assert.equal(matchesPlatforms(game('a', 'co', 'Console'), ['co', 'win']), true);
    assert.equal(matchesPlatforms(game('a', 'co', 'Console'), ['win']), false);
    assert.equal(matchesPlatforms(game('a', null, null), ['win']), false, 'a game without platform is hidden by a filter');
});

test('host systems get readable names', () => {
    assert.equal(hostOsName('LINUX'), 'Linux');
    assert.equal(hostOsName('MAC_OS'), 'macOS');
    assert.equal(hostOsName('BEOS'), 'BEOS');
    assert.equal(hostOsName(null), '');
});
