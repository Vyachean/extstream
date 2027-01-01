import assert from 'node:assert/strict';
import {
    clearNotificationError,
    clearPollError,
    eligibleNotifications,
    shouldReportNotificationError,
    shouldReportPollError,
} from './poll.js';

const pending = [
    { uuid: 'matching', version: '2.4.6', marker: 'kept' },
    { uuid: 'stale', version: '2.4.6' },
    { uuid: 'native', version: '2.4.6' },
    { uuid: 'missing', version: '2.4.6' },
];
const sources = [
    { uuid: 'matching', state: 'pending', available_version: '2.4.6' },
    { uuid: 'stale', state: 'pending', available_version: '2.4.5' },
    { uuid: 'native', state: 'pending', available_version: '2.4.6' },
    { uuid: 'missing', state: 'installed', available_version: '2.4.6' },
];
const eligible = eligibleNotifications(pending, sources, (uuid) =>
    uuid === 'native' ? { hasUpdate: true } : { hasUpdate: false },
);
assert.deepEqual(eligible, [pending[0]]);
assert.equal(eligible[0].marker, 'kept');

const errors = new Set();
assert.equal(shouldReportPollError(errors, new Error('first\nreason')), true);
assert.equal(shouldReportPollError(errors, new Error('first reason')), false);
assert.equal(errors.has('poll: first reason'), true);
assert.equal(shouldReportPollError(errors, { reason: 'unknown shape' }), true);
assert.equal(shouldReportPollError(errors, { message: 'readable failure' }), true);
assert.equal(errors.has('poll: readable failure'), true);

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

for (let index = 0; index < 8; index += 1) {
    assert.equal(shouldReportNotificationError(errors, 'live-uuid', `reason ${index}`), true);
}
assert.equal(shouldReportNotificationError(errors, 'live-uuid', 'reason 0'), false);
assert.equal(shouldReportNotificationError(errors, 'live-uuid', 'ninth distinct reason'), false);
assert.equal(shouldReportNotificationError(errors, 'other-uuid', 'independent'), true);
clearNotificationError(errors, 'live-uuid');
assert.equal(
    [...errors].some((reason) => reason.startsWith('notify:live-uuid: ')),
    false,
);
assert.equal(errors.has('notify:other-uuid: independent'), true);
