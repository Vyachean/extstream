import assert from 'node:assert/strict';
import test from 'node:test';
import type { SourceRow } from '../companion/client-views.js';
import { createSourceListRow, SourceListState } from '../companion/preferences-source-list.js';

class TestRow {
    public title = '';
    public subtitle = '';
    public focusCount = 0;

    public grab_focus(): boolean {
        this.focusCount += 1;
        return true;
    }

    public set_title(value: string): void {
        this.title = value;
    }

    public set_subtitle(value: string): void {
        this.subtitle = value;
    }
}

function source(uuid: string, version: string | null = null): SourceRow {
    return {
        available_version: version,
        installed_version: null,
        mode: 'notify',
        state: 'registered',
        url: `https://github.com/owner/${uuid}`,
        uuid,
    };
}

function setup(): {
    readonly added: TestRow[];
    readonly focused: Set<TestRow>;
    readonly reconcile: (
        rows: readonly SourceRow[],
    ) => ReturnType<SourceListState<TestRow>['reconcile']>;
    readonly removed: TestRow[];
    readonly state: SourceListState<TestRow>;
} {
    const state = new SourceListState<TestRow>();
    const added: TestRow[] = [];
    const removed: TestRow[] = [];
    const focused = new Set<TestRow>();
    const port = {
        add: (row: TestRow) => added.push(row),
        create: (_source: SourceRow) => new TestRow(),
        isFocused: (row: TestRow) => focused.has(row),
        remove: (row: TestRow) => removed.push(row),
    };
    const reconcile = (
        rows: readonly SourceRow[],
    ): ReturnType<SourceListState<TestRow>['reconcile']> =>
        state.reconcile(
            rows,
            port,
            (item) => item.uuid,
            (item) => item.available_version ?? 'none',
        );
    return { added, focused, reconcile, removed, state };
}

await test('adds rows in incoming order and publishes latest source and snapshot lookup', () => {
    const { added, reconcile, state } = setup();
    reconcile([source('one'), source('two')]);
    assert.deepEqual(
        state.sources.map((item) => item.uuid),
        ['one', 'two'],
    );
    assert.deepEqual(added, state.rows);
    assert.equal(state.sourceLookup.get('one')?.uuid, 'one');
    const update = source('one', 'v2');
    reconcile([update, source('two')]);
    assert.equal(state.sourceLookup.get('one'), update);
    assert.equal(
        state.sourceSnapshots.get('one'),
        JSON.stringify([
            update.url,
            update.mode,
            update.installed_version,
            update.available_version,
            update.state,
        ]),
    );
    assert.equal(state.rows[0]?.subtitle, 'v2');
});

await test('source-list adapter extracts the native row from the overview bundle', () => {
    const nativeRow = new TestRow();
    const item = source('adapter');
    const opened: SourceRow[] = [];
    const onOpen = (openedSource: SourceRow): void => {
        opened.push(openedSource);
    };
    const result = createSourceListRow(
        (received, callback) => {
            assert.equal(received, item);
            assert.equal(callback, onOpen);
            callback(received);
            return { row: nativeRow, source: received };
        },
        item,
        onOpen,
    );
    assert.equal(result, nativeRow);
    assert.deepEqual(opened, [item]);
});

await test('mixed reconciliation retains order, appends new rows, removes exact rows, and clamps fallback', () => {
    const { added, focused, reconcile, removed, state } = setup();
    reconcile([source('one'), source('two'), source('three'), source('four')]);
    const [one, two, three, four] = state.rows;
    assert.ok(one);
    assert.ok(two);
    assert.ok(three);
    assert.ok(four);
    const initialAdds = [...added];
    added.length = 0;
    focused.add(four);

    const latestThree = source('three', 'v3');
    const latestOne = source('one', 'v2');
    const newSource = source('new');
    const change = reconcile([latestThree, newSource, latestOne]);

    assert.deepEqual(state.rows, [one, three, added[0]]);
    assert.deepEqual(
        state.sources.map((item) => item.uuid),
        ['one', 'three', 'new'],
    );
    assert.equal(added.length, 1);
    assert.equal(state.rows[2]?.subtitle, 'none');
    assert.deepEqual(removed, [two, four]);
    assert.equal(state.sourceLookup.get('one'), latestOne);
    assert.equal(state.sourceLookup.get('three'), latestThree);
    assert.equal(state.sourceLookup.has('two'), false);
    assert.equal(state.sourceLookup.has('four'), false);
    assert.equal(state.sourceLookup.get('new'), newSource);
    assert.equal(change.removedFocusIndex, 3);
    assert.equal(state.focusFallback(change.removedFocusIndex, new TestRow()), state.rows[2]);
    assert.deepEqual(initialAdds, [one, two, three, four]);
});

await test('retains row identities and display order when incoming retained rows reorder', () => {
    const { reconcile, state } = setup();
    reconcile([source('one'), source('two')]);
    const original = [...state.rows];
    const change = reconcile([source('two'), source('one')]);
    assert.deepEqual(state.rows, original);
    assert.deepEqual(
        state.sources.map((item) => item.uuid),
        ['one', 'two'],
    );
    assert.equal(change.previousFingerprint, change.nextFingerprint);
});

await test('reports the focused removed row index, including a focused descendant', () => {
    const { focused, reconcile, state } = setup();
    reconcile([source('one'), source('two'), source('three')]);
    const [firstRow, childFocusOwner, thirdRow] = state.rows;
    assert.ok(firstRow);
    assert.ok(childFocusOwner);
    assert.ok(thirdRow);
    focused.add(childFocusOwner);
    const change = reconcile([source('one'), source('three')]);
    assert.equal(change.removedFocusIndex, 1);
    assert.deepEqual(state.rows, [firstRow, thirdRow]);
    assert.equal(state.focusFallback(change.removedFocusIndex, new TestRow()), thirdRow);
});

await test('uses the Add button when the focused removed row leaves the list empty', () => {
    const { focused, reconcile, state } = setup();
    reconcile([source('one')]);
    const [row] = state.rows;
    assert.ok(row);
    focused.add(row);
    const addButton = new TestRow();
    const change = reconcile([]);
    assert.equal(change.removedFocusIndex, 0);
    assert.equal(state.focusFallback(change.removedFocusIndex, addButton), addButton);
});

await test('does not request a focus move when no focused row was removed', () => {
    const { focused, reconcile, state } = setup();
    reconcile([source('one'), source('two')]);
    const [row] = state.rows;
    assert.ok(row);
    focused.add(row);
    assert.equal(reconcile([source('one')]).removedFocusIndex, -1);
    focused.clear();
    assert.equal(reconcile([]).removedFocusIndex, -1);
});
