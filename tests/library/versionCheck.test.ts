import { test } from 'node:test';
import assert from 'node:assert/strict';
import { compareOverall, overallVersion } from '../../src/lib/versionCheck.ts';

test('the overall version is the first two parts', () => {
    assert.equal(overallVersion('0.7.1'), '0.7');
    assert.equal(overallVersion('0.8.0-rc.1'), '0.8');
    assert.equal(overallVersion('1.12'), '1.12');
    assert.equal(overallVersion('unknown'), null);
    assert.equal(overallVersion(null), null);
});

test('only the fix part differs: no mismatch', () => {
    assert.equal(compareOverall('0.8.0', '0.8.3'), null);
    assert.equal(compareOverall('0.8.5', '0.8.0'), null);
});

test('an older overall version is outdated, a later one newer', () => {
    assert.equal(compareOverall('0.7.2', '0.8.0'), 'outdated');
    assert.equal(compareOverall('0.9.0', '1.0.0'), 'outdated');
    assert.equal(compareOverall('0.8.0', '0.7.9'), 'newer');
    assert.equal(compareOverall('0.10.0', '0.9.0'), 'newer');
});

test('an unknown backend version is not compared', () => {
    assert.equal(compareOverall('0.8.0', 'unknown'), null);
    assert.equal(compareOverall('0.8.0', null), null);
});
