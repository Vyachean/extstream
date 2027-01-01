import assert from 'node:assert/strict';
import test from 'node:test';
import { PreferencesOperation, type OperationKind } from '../companion/preferences-operation.js';

class TestCancellable {
    public cancelled = false;
    public cancel(): void {
        this.cancelled = true;
    }
}

await test('begin and finish track the exact operation and its kind', () => {
    const operation = new PreferencesOperation<TestCancellable>();
    const cancellable = new TestCancellable();
    const token = operation.begin('preview', cancellable);

    // @ts-expect-error Operation kinds are a closed set.
    operation.begin('invalid', new TestCancellable());

    assert.ok(token);
    assert.equal(operation.busy, true);
    assert.equal(operation.kind, 'preview');
    assert.equal(operation.applying, false);
    assert.deepEqual(operation.finish(token), { pop: false, refresh: false });
    assert.equal(operation.busy, false);
    assert.equal(operation.cancellable, null);
});

await test('overlap queues only one refresh and finish consumes it once', () => {
    const operation = new PreferencesOperation<TestCancellable>();
    const token = operation.begin('preview', new TestCancellable());
    assert.ok(token);

    assert.equal(operation.begin('refresh', new TestCancellable()), null);
    assert.equal(operation.begin('apply', new TestCancellable()), null);
    assert.equal(operation.hasQueuedRefresh, true);
    assert.deepEqual(operation.finish(token), { pop: false, refresh: true });
    assert.equal(operation.finish(token), null);
});

await test('stale completion cannot release a newer owner', () => {
    const operation = new PreferencesOperation<TestCancellable>();
    const oldToken = operation.begin('preview', new TestCancellable());
    assert.ok(oldToken);
    assert.deepEqual(operation.finish(oldToken), { pop: false, refresh: false });

    const newCancellable = new TestCancellable();
    const newToken = operation.begin('source-preview', newCancellable);
    assert.ok(newToken);
    assert.equal(operation.finish(oldToken), null);
    assert.equal(operation.kind, 'source-preview');
    assert.equal(operation.cancellable, newCancellable);
    assert.equal(operation.busy, true);
});

await test('read close cancels the current operation and prevents later work', () => {
    const operation = new PreferencesOperation<TestCancellable>();
    const cancellable = new TestCancellable();
    const token = operation.begin('refresh', cancellable);
    assert.ok(token);

    assert.equal(operation.close(), 'closed');
    assert.equal(cancellable.cancelled, true);
    assert.equal(operation.begin('preview', new TestCancellable()), null);
    operation.requestRefresh();
    assert.deepEqual(operation.finish(token), { pop: false, refresh: false });
    assert.equal(operation.isClosed, true);
});

await test('both mutation kinds refuse close without cancelling and coalesce pop plus refresh', () => {
    const mutationKinds = ['apply', 'source-apply'] satisfies readonly OperationKind[];
    for (const kind of mutationKinds) {
        const operation = new PreferencesOperation<TestCancellable>();
        const cancellable = new TestCancellable();
        const token = operation.begin(kind, cancellable);
        assert.ok(token);
        assert.equal(operation.applying, true);
        operation.requestPop();
        operation.requestPop();
        operation.requestRefresh();

        assert.equal(operation.close(), 'refused');
        assert.equal(operation.isClosed, false);
        assert.equal(cancellable.cancelled, false);
        assert.deepEqual(operation.finish(token), { pop: true, refresh: true });
        assert.equal(operation.hasQueuedPop, false);
    }
});
