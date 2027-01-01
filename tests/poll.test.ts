import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
    clearNotificationError,
    clearPollError,
    clearResolvedNotificationErrors,
    eligibleNotifications,
    shouldReportNotificationError,
    shouldReportPollError,
} from '../companion/poll.js';

interface PendingFixture {
    readonly uuid: string;
    readonly version: string;
    readonly marker?: string;
}

await test('eligibleNotifications keeps only exact, unnotified, recognized pending entries', () => {
    const pending: readonly PendingFixture[] = [
        { marker: 'kept', uuid: 'matching', version: '2.4.6' },
        { uuid: 'stale', version: '2.4.6' },
        { uuid: 'native', version: '2.4.6' },
        { uuid: 'missing', version: '2.4.6' },
    ];
    const sources = [
        { available_version: '2.4.6', state: 'pending', uuid: 'matching' },
        { available_version: '2.4.5', state: 'pending', uuid: 'stale' },
        { available_version: '2.4.6', state: 'pending', uuid: 'native' },
        { available_version: '2.4.6', state: 'installed', uuid: 'missing' },
    ];
    const eligible = eligibleNotifications(pending, sources, (uuid) =>
        uuid === 'native' ? { hasUpdate: true } : { hasUpdate: false },
    );
    assert.deepEqual(eligible, [pending[0]]);
    assert.equal(eligible[0]?.marker, 'kept');
});

await test('shouldReportPollError normalizes reasons and suppresses exact repeats', () => {
    const errors = new Set<string>();
    assert.equal(shouldReportPollError(errors, new Error('first\nreason')), true);
    assert.equal(shouldReportPollError(errors, new Error('first reason')), false);
    assert.equal(errors.has('poll: first reason'), true);
    assert.equal(shouldReportPollError(errors, { reason: 'unknown shape' }), true);
    assert.equal(errors.has('poll: unknown error'), true);
    assert.equal(shouldReportPollError(errors, { message: 'readable failure' }), true);
    assert.equal(errors.has('poll: readable failure'), true);
});

await test('read diagnostics are bounded to 32 and cleared by operation', () => {
    const errors = new Set<string>();
    assert.equal(shouldReportPollError(errors, new Error('first reason')), true);
    for (let index = 0; index < 40; index += 1) {
        shouldReportPollError(errors, `failure ${index}`, 'read');
    }
    assert.equal([...errors].filter((reason) => reason.startsWith('read: ')).length, 32);
    assert.equal(errors.has('poll: first reason'), false);
    assert.equal(errors.has('read: failure 39'), true);
    clearPollError(errors, 'read');
    assert.equal(
        [...errors].some((reason) => reason.startsWith('read: ')),
        false,
    );
});

await test('notification diagnostics are bounded per pending UUID and cleared on recovery', () => {
    const errors = new Set<string>();
    for (let index = 0; index < 8; index += 1) {
        assert.equal(shouldReportNotificationError(errors, 'live-uuid', `reason ${index}`), true);
    }
    assert.equal(shouldReportNotificationError(errors, 'live-uuid', 'reason 0'), false);
    assert.equal(
        shouldReportNotificationError(errors, 'live-uuid', 'ninth distinct reason'),
        false,
    );
    assert.equal(shouldReportNotificationError(errors, 'other-uuid', 'independent'), true);
    clearNotificationError(errors, 'live-uuid');
    assert.equal(
        [...errors].some((reason) => reason.startsWith('notify:live-uuid: ')),
        false,
    );
    assert.equal(errors.has('notify:other-uuid: independent'), true);
});

await test('resolved UUID notification diagnostics clear and can report again if UUID returns', () => {
    const errors = new Set<string>();
    shouldReportNotificationError(errors, 'vanished-uuid', new Error('Shell rejected update'));
    shouldReportNotificationError(errors, 'live-uuid', new Error('Shell rejected update'));
    shouldReportPollError(errors, new Error('CLI unavailable'), 'read:sources');

    clearResolvedNotificationErrors(errors, new Set(['live-uuid']));

    assert.equal(errors.has('notify:vanished-uuid: Shell rejected update'), false);
    assert.equal(errors.has('notify:live-uuid: Shell rejected update'), true);
    assert.equal(errors.has('read:sources: CLI unavailable'), true);
    assert.equal(
        shouldReportNotificationError(errors, 'vanished-uuid', new Error('Shell rejected update')),
        true,
    );
    assert.equal(
        shouldReportNotificationError(errors, 'vanished-uuid', new Error('Shell rejected update')),
        false,
    );
});
