import assert from 'node:assert/strict';
import test from 'node:test';
import { PreferencesOperation, type CancellablePort } from '../companion/preferences-operation.js';
import {
    PreferencesWindowLifecycle,
    type PreferencesWindowLifecyclePorts,
    type WindowLifecycleScheduler,
} from '../companion/preferences-window-lifecycle.js';

class TestCancellable implements CancellablePort {
    public cancelled = false;
    public cancel(): void {
        this.cancelled = true;
    }
}

interface TestScheduler extends WindowLifecycleScheduler {
    readonly callbacks: Map<number, () => boolean>;
    readonly removed: number[];
    readonly intervals: number[];
    fire: (sourceId: number) => boolean;
}

function makeScheduler(events: string[]): TestScheduler {
    let nextId = 1;
    const callbacks = new Map<number, () => boolean>();
    const removed: number[] = [];
    const intervals: number[] = [];
    const add = (callback: () => boolean): number => {
        const id = nextId;
        nextId += 1;
        callbacks.set(id, callback);
        return id;
    };
    return {
        callbacks,
        fire(sourceId: number) {
            const callback = callbacks.get(sourceId);
            assert.ok(callback);
            const keep = callback();
            if (!keep) {
                callbacks.delete(sourceId);
            }
            return keep;
        },
        idle_add(callback: () => boolean) {
            events.push('idle-scheduled');
            return add(callback);
        },
        intervals,
        remove(sourceId: number) {
            removed.push(sourceId);
            callbacks.delete(sourceId);
        },
        removed,
        timeout_add_seconds(seconds: number, callback: () => boolean) {
            intervals.push(seconds);
            return add(callback);
        },
    };
}

interface Fixture {
    readonly events: string[];
    readonly lifecycle: PreferencesWindowLifecycle<TestCancellable>;
    readonly operation: PreferencesOperation<TestCancellable>;
    readonly pages: { canPop: boolean; set_can_pop: (value: boolean) => void }[];
    readonly scheduler: TestScheduler;
    readonly cancellables: TestCancellable[];
    readonly state: { current: boolean; deletable: boolean };
}

function makeFixture(): Fixture {
    const events: string[] = [];
    const scheduler = makeScheduler(events);
    const operation = new PreferencesOperation<TestCancellable>();
    const state = { current: true, deletable: true };
    const pages = [0, 1].map(() => ({
        canPop: true,
        set_can_pop(value: boolean) {
            this.canPop = value;
        },
    }));
    const cancellables: TestCancellable[] = [];
    const ports: PreferencesWindowLifecyclePorts<TestCancellable> = {
        createCancellable: () => {
            const cancellable = new TestCancellable();
            cancellables.push(cancellable);
            return cancellable;
        },
        isCurrent: () => state.current,
        onCloseRefused: () => {
            events.push('close-refused');
        },
        onDropReview: () => {
            events.push('drop-review');
        },
        onPop: () => {
            events.push('pop');
        },
        onRefresh: () => {
            events.push('refresh');
        },
        onSetBusy: (busy) => {
            events.push(`busy:${busy}`);
        },
        onShowApplyStatus: () => {
            events.push('apply-status');
        },
        pages,
        scheduler,
        window: {
            get_deletable: () => state.deletable,
            set_deletable: (value) => {
                state.deletable = value;
            },
        },
    };
    return {
        cancellables,
        events,
        lifecycle: new PreferencesWindowLifecycle(operation, ports),
        operation,
        pages,
        scheduler,
        state,
    };
}

function deferred(): { promise: Promise<void>; resolve: () => void } {
    let resolve!: () => void;
    const promise = new Promise<void>((done) => {
        resolve = done;
    });
    return { promise, resolve };
}

await test('startup schedules one 30-second refresh and reentrant refreshes coalesce', async () => {
    const fixture = makeFixture();
    fixture.lifecycle.start();
    fixture.lifecycle.start();
    assert.equal(fixture.events.filter((event) => event === 'refresh').length, 1);
    const { timerId } = fixture.lifecycle;
    assert.notEqual(timerId, 0);
    assert.equal(fixture.scheduler.callbacks.size, 1);
    assert.deepEqual(fixture.scheduler.intervals, [30]);

    const gate = deferred();
    const running = fixture.lifecycle.exclusive('refresh', () => gate.promise);
    let reentrantStarted = false;
    await fixture.lifecycle.exclusive('refresh', () => {
        reentrantStarted = true;
        return Promise.resolve();
    });
    assert.equal(reentrantStarted, false);
    assert.equal(fixture.operation.hasQueuedRefresh, true);
    gate.resolve();
    await running;
    const idleId = fixture.lifecycle.refreshIdleId;
    assert.notEqual(idleId, 0);
    assert.equal(fixture.scheduler.fire(idleId), false);
    assert.equal(fixture.lifecycle.refreshIdleId, 0);
    assert.equal(fixture.events.filter((event) => event === 'refresh').length, 2);
});

await test('closing cancels an active read and removes periodic and queued idle sources', async () => {
    const fixture = makeFixture();
    fixture.lifecycle.start();
    const readGate = deferred();
    const running = fixture.lifecycle.exclusive('refresh', () => readGate.promise);
    await fixture.lifecycle.exclusive('refresh', () => Promise.resolve());
    readGate.resolve();
    await running;
    const { timerId } = fixture.lifecycle;
    const idleId = fixture.lifecycle.refreshIdleId;
    const staleTimerCallback = fixture.scheduler.callbacks.get(timerId);
    const staleIdleCallback = fixture.scheduler.callbacks.get(idleId);
    assert.ok(staleTimerCallback);
    assert.ok(staleIdleCallback);
    assert.notEqual(timerId, 0);
    assert.notEqual(idleId, 0);

    const previewGate = deferred();
    const preview = fixture.lifecycle.exclusive('preview', () => previewGate.promise);
    const cancellable = fixture.cancellables.at(-1);
    assert.ok(cancellable);
    assert.equal(fixture.lifecycle.handleCloseRequest(), false);
    assert.equal(cancellable.cancelled, true);
    assert.ok(fixture.events.includes('drop-review'));
    assert.deepEqual(fixture.scheduler.removed, [timerId, idleId]);
    assert.equal(fixture.lifecycle.timerId, 0);
    assert.equal(fixture.lifecycle.refreshIdleId, 0);
    const refreshCount = fixture.events.filter((event) => event === 'refresh').length;
    assert.equal(staleTimerCallback(), false);
    assert.equal(staleIdleCallback(), false);
    assert.equal(fixture.events.filter((event) => event === 'refresh').length, refreshCount);
    previewGate.resolve();
    await preview;
});

await test('mutation refuses close, blocks pop, then restores native navigation after rejection', async () => {
    const fixture = makeFixture();
    fixture.lifecycle.start();
    const failure = new Error('apply rejected');
    const gate = deferred();
    const applying = fixture.lifecycle.exclusive('apply', async () => {
        await gate.promise;
        throw failure;
    });
    assert.equal(fixture.state.deletable, false);
    assert.deepEqual(
        fixture.pages.map((page) => page.canPop),
        [false, false],
    );
    assert.equal(fixture.lifecycle.handleCloseRequest(), true);
    assert.ok(fixture.events.includes('close-refused'));
    gate.resolve();
    await assert.rejects(applying, failure);
    assert.equal(fixture.state.deletable, true);
    assert.deepEqual(
        fixture.pages.map((page) => page.canPop),
        [true, true],
    );
    assert.ok(fixture.events.includes('apply-status'));
    assert.ok(fixture.events.includes('busy:false'));
});

await test('queued idle refresh is scheduled before requested pop and runs after it', async () => {
    const fixture = makeFixture();
    const gate = deferred();
    const running = fixture.lifecycle.exclusive('source-apply', () => gate.promise);
    fixture.operation.requestRefresh();
    fixture.operation.requestPop();
    gate.resolve();
    await running;
    const idleId = fixture.lifecycle.refreshIdleId;
    assert.notEqual(idleId, 0);
    assert.ok(fixture.events.indexOf('idle-scheduled') > fixture.events.indexOf('busy:false'));
    assert.ok(fixture.events.indexOf('pop') > fixture.events.indexOf('idle-scheduled'));
    assert.equal(fixture.events.filter((event) => event === 'refresh').length, 0);
    fixture.scheduler.fire(idleId);
    assert.ok(fixture.events.indexOf('refresh') > fixture.events.indexOf('pop'));
});

await test('stale source callbacks do not touch a replacement window', async () => {
    const fixture = makeFixture();
    fixture.lifecycle.start();
    const { timerId } = fixture.lifecycle;
    const before = fixture.events.length;
    fixture.state.current = false;
    assert.equal(fixture.scheduler.fire(timerId), false);
    assert.equal(fixture.events.length, before);

    const replacement = makeFixture();
    const gate = deferred();
    let actionEntered = false;
    const pending = replacement.lifecycle.exclusive('refresh', () => {
        actionEntered = true;
        return gate.promise;
    });
    assert.equal(actionEntered, true);
    assert.ok(replacement.events.includes('busy:true'));
    assert.equal(replacement.operation.busy, true);
    replacement.operation.requestRefresh();
    replacement.operation.requestPop();
    const eventsBeforeStaleCompletion = replacement.events.length;
    replacement.state.current = false;
    fixture.state.current = false;
    gate.resolve();
    await pending;
    assert.equal(replacement.operation.busy, false);
    assert.equal(replacement.lifecycle.refreshIdleId, 0);
    assert.equal(replacement.scheduler.callbacks.size, 0);
    assert.equal(replacement.events.length, eventsBeforeStaleCompletion);
    assert.equal(replacement.events.includes('busy:false'), false);
    assert.equal(replacement.events.includes('pop'), false);
    assert.equal(replacement.events.includes('idle-scheduled'), false);
    assert.equal(replacement.events.includes('refresh'), false);
});

await test('closed and stale operations return without touching UI or starting actions', async () => {
    const fixture = makeFixture();
    assert.equal(fixture.operation.close(), 'closed');
    let actionStarted = false;
    await fixture.lifecycle.exclusive('apply', () => {
        actionStarted = true;
        return Promise.resolve();
    });
    assert.equal(actionStarted, false);
    assert.equal(fixture.cancellables.length, 1);
    assert.deepEqual(fixture.events, []);
    assert.equal(fixture.state.deletable, true);
    assert.deepEqual(
        fixture.pages.map((page) => page.canPop),
        [true, true],
    );
});
