import assert from 'node:assert/strict';
import test from 'node:test';
import type { SourceActionPreview, SourceActionResult } from '../companion/client-review.js';
import {
    deferred,
    flush,
    harness,
    preview,
    result,
    row,
    SNAPSHOT,
} from './preferences-source-flow-fixtures.js';

await test('missing source refuses preview without calling the client', async () => {
    const h = harness({ missing: true });
    await h.flow.begin(row(), 'auto');
    assert.deepEqual(h.previews, []);
    assert.equal(h.flow.reviewed, null);
    assert.match(h.controls.sourceReviewStatus.label, /no longer tracked/u);
});

await test('selecting the current mode is a no-op that clears any review', async () => {
    const h = harness();
    await h.flow.begin(row('auto'), 'auto');
    assert.deepEqual(h.previews, []);
    assert.equal(h.flow.reviewed, null);
    assert.equal(
        h.controls.sourceReviewStatus.label,
        'Already using Apply automatically. No action is needed.',
    );
    await h.flow.begin(row('auto'), 'remove');
    assert.deepEqual(h.previews, ['remove']);
});

await test('preview keeps the exact returned object and its creation snapshot', async () => {
    const reviewed = Object.freeze(
        Object.assign(preview({ action: 'auto' }), {
            restrictions: Object.freeze([]),
        }),
    );
    const h = harness({ previewResult: () => Promise.resolve(reviewed) });
    await h.flow.begin(row(), 'auto');
    assert.equal(h.flow.reviewed, reviewed);
    assert.equal(h.flow.reviewedSnapshot, SNAPSHOT);
    assert.equal(h.controls.sourceConfirm.sensitive, true);
    assert.equal(h.controls.sourceConfirm.label, 'Apply automatically');
    await h.flow.apply();
    assert.equal(h.applied[0], reviewed);
});

await test('restricted review refuses confirm without mutation', async () => {
    const h = harness({
        previewResult: () =>
            Promise.resolve(preview({ restrictions: ['pending delivery blocks automatic mode'] })),
    });
    await h.flow.begin(row(), 'auto');
    assert.equal(h.controls.sourceConfirm.sensitive, false);
    await h.flow.apply();
    assert.deepEqual(h.applied, []);
    assert.match(h.controls.sourceReviewStatus.label, /Pending delivery must finish/u);
});

await test('confirm without review or while busy does not start a second mutation', async () => {
    const pending = deferred<SourceActionResult>();
    const h = harness({ applyResult: () => pending.promise });
    await h.flow.apply();
    assert.match(h.controls.sourceReviewStatus.label, /Choose a source action/u);
    await h.flow.begin(row(), 'auto');
    const first = h.flow.apply();
    await h.flow.apply();
    assert.equal(h.applied.length, 1);
    pending.resolve(result('auto'));
    await first;
});

await test('cancelled preview never publishes a review', async () => {
    const pending = deferred<SourceActionPreview>();
    const h = harness({ previewResult: () => pending.promise });
    const started = h.flow.begin(row(), 'auto');
    h.operation.cancellable?.cancel();
    pending.resolve(preview());
    await started;
    assert.equal(h.flow.reviewed, null);
    assert.equal(h.flow.reviewedSnapshot, null);
});

await test('closed during deferred preview never publishes or updates widgets', async () => {
    const pending = deferred<SourceActionPreview>();
    const h = harness({ previewResult: () => pending.promise });
    const started = h.flow.begin(row(), 'auto');
    await flush();
    h.operation.close();
    const before = Object.fromEntries(
        Object.entries(h.controls).map(([key, control]) => [
            key,
            {
                classes: [...control.classes],
                expanded: control.expanded,
                label: control.label,
                sensitive: control.sensitive,
                visible: control.visible,
            },
        ]),
    );
    pending.resolve(preview());
    await started;
    assert.equal(h.flow.reviewed, null);
    assert.deepEqual(
        Object.fromEntries(
            Object.entries(h.controls).map(([key, control]) => [
                key,
                {
                    classes: [...control.classes],
                    expanded: control.expanded,
                    label: control.label,
                    sensitive: control.sensitive,
                    visible: control.visible,
                },
            ]),
        ),
        before,
    );
});

await test('begin after close does not reset state or update widgets', async () => {
    const h = harness();
    await h.flow.begin(row(), 'auto');
    await h.flow.apply();
    const before = Object.fromEntries(
        Object.entries(h.controls).map(([key, control]) => [
            key,
            {
                classes: [...control.classes],
                expanded: control.expanded,
                label: control.label,
                sensitive: control.sensitive,
                visible: control.visible,
            },
        ]),
    );
    const { resultMessage } = h.flow;
    const previewCount = h.previews.length;
    const appliedCount = h.applied.length;
    h.operation.close();
    await h.flow.begin(row('auto'), 'auto');
    assert.equal(h.flow.resultMessage, resultMessage);
    assert.equal(h.previews.length, previewCount);
    assert.equal(h.applied.length, appliedCount);
    assert.deepEqual(
        Object.fromEntries(
            Object.entries(h.controls).map(([key, control]) => [
                key,
                {
                    classes: [...control.classes],
                    expanded: control.expanded,
                    label: control.label,
                    sensitive: control.sensitive,
                    visible: control.visible,
                },
            ]),
        ),
        before,
    );
});

await test('refused preview reports the error and keeps no review', async () => {
    const h = harness({ previewResult: () => Promise.reject(new Error('stale state')) });
    await h.flow.begin(row(), 'auto');
    assert.equal(h.flow.reviewed, null);
    assert.equal(
        h.controls.sourceReviewStatus.label,
        'Source action preview refused or failed. No source was changed. stale state',
    );
    assert.equal(h.controls.sourceConfirm.sensitive, false);
});

await test('successful remove clears review, requests pop and refresh', async () => {
    const h = harness({ previewResult: () => Promise.resolve(preview({ action: 'remove' })) });
    await h.flow.begin(row(), 'remove');
    await h.flow.apply();
    assert.equal(h.applied.length, 1);
    assert.equal(h.applied[0]?.action, 'remove');
    assert.equal(h.flow.reviewed, null);
    const message = 'Tracking stopped; installed files kept for title:example@example.test.';
    assert.equal(h.flow.resultMessage, message);
    assert.deepEqual(h.toasts, [message]);
    assert.deepEqual(h.counts, { pops: 1, refreshes: 1 });
});

await test('successful non-remove change refreshes without popping', async () => {
    const h = harness();
    await h.flow.begin(row(), 'auto');
    await h.flow.apply();
    assert.deepEqual(h.counts, { pops: 0, refreshes: 1 });
    assert.equal(h.flow.resultMessage, 'Automatic mode set for title:example@example.test.');
});

await test('first refresh keeps the success result and a later list change expires it', async () => {
    const h = harness();
    await h.flow.begin(row(), 'auto');
    await h.flow.apply();
    h.flow.completeListRefresh(true);
    assert.notEqual(h.flow.resultMessage, null);
    h.flow.completeListRefresh(false);
    assert.notEqual(h.flow.resultMessage, null);
    h.flow.completeListRefresh(true);
    assert.equal(h.flow.resultMessage, null);
});

await test('uncertain failure is reported once and never retried automatically', async () => {
    const h = harness({ applyResult: () => Promise.reject(new Error('socket closed')) });
    await h.flow.begin(row(), 'auto');
    await h.flow.apply();
    assert.equal(h.applied.length, 1);
    assert.equal(h.flow.reviewed, null);
    assert.match(
        h.controls.sourceReviewStatus.label,
        /Do not retry automatically\. socket closed/u,
    );
    assert.deepEqual(h.toasts, ['Source action needs attention']);
    assert.deepEqual(h.counts, { pops: 0, refreshes: 1 });
    h.flow.completeListRefresh(true);
    assert.match(h.flow.resultMessage ?? '', /^Could not confirm source action\./u);
    await h.flow.apply();
    assert.equal(h.applied.length, 1);
});

await test('prepareSelection drops the result and review; dropReview leaves widgets untouched', async () => {
    const h = harness();
    await h.flow.begin(row(), 'auto');
    await h.flow.apply();
    h.flow.prepareSelection();
    assert.equal(h.flow.resultMessage, null);
    await h.flow.begin(row(), 'remove');
    const { label } = h.controls.sourceReviewStatus;
    h.flow.dropReview();
    assert.equal(h.flow.reviewed, null);
    assert.equal(h.controls.sourceReviewStatus.label, label);
});

await test('control sync follows the latest list row', () => {
    const h = harness({ latest: null });
    h.flow.syncControls();
    assert.equal(h.controls.detailNotify.sensitive, false);
    h.setLatest(row('notify'));
    h.flow.syncControls();
    assert.equal(h.controls.detailNotify.sensitive, true);
    assert.equal(h.controls.detailNotify.label, 'Current');
    assert.equal(h.controls.detailAuto.label, 'Choose');
    assert.equal(h.controls.detailAuto.classes.has('suggested-action'), true);
    assert.equal(h.controls.detailNotify.classes.has('suggested-action'), false);
});

await test('the shared operation reports source-preview while a preview runs', async () => {
    const pending = deferred<SourceActionPreview>();
    const h = harness({ previewResult: () => pending.promise });
    const started = h.flow.begin(row(), 'auto');
    await flush();
    assert.equal(h.operation.kind, 'source-preview');
    assert.equal(h.controls.sourceGroup.visible, true);
    pending.resolve(preview());
    await started;
});
