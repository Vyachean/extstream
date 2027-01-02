import assert from 'node:assert/strict';
import test from 'node:test';
import type { SourceActionPreview } from '../companion/client-review.js';
import type { SourceRow } from '../companion/client-views.js';
import { sourceSnapshot } from '../companion/preferences-presentation.js';
import { reconcilePreferencesRefresh } from '../companion/preferences-refresh.js';
import {
    createSourceActionFlow,
    type SourceFlowCallbacks,
} from '../companion/preferences-source-flow.js';
import type { SourceFlowView } from '../companion/preferences-source-review.js';
import {
    SourceListState,
    type SourceListPort,
    type SourceListRow,
} from '../companion/preferences-source-list.js';
import {
    preview,
    result,
    row as sourceRow,
    testCancellable,
    type TestCancellable,
} from './preferences-source-flow-fixtures.js';

class Widget implements SourceListRow {
    public classes = new Set<string>();
    public expanded = false;
    public focused = false;
    public label = '';
    public sensitive = true;
    public subtitle = '';
    public title = '';
    public visible = false;

    public add_css_class(name: string): void {
        this.classes.add(name);
    }
    public get_label(): string {
        return this.label;
    }
    public grab_focus(): boolean {
        this.focused = true;
        return true;
    }
    public remove_css_class(name: string): void {
        this.classes.delete(name);
    }
    public set_expanded(value: boolean): void {
        this.expanded = value;
    }
    public set_label(value: string): void {
        this.label = value;
    }
    public set_sensitive(value: boolean): void {
        this.sensitive = value;
    }
    public set_subtitle(value: string): void {
        this.subtitle = value;
    }
    public set_title(value: string): void {
        this.title = value;
    }
    public set_visible(value: boolean): void {
        this.visible = value;
    }
}

type TestRow = Widget;
const noOperation = (): void => undefined;

interface TestWidgets extends SourceFlowView {
    readonly detailNotify: SourceFlowView['detailNotify'] & Widget;
    readonly detailPage: Widget;
    readonly detailSummary: Widget;
    readonly detailText: Widget;
    readonly emptyGuidance: Widget;
    readonly sourceReviewStatus: SourceFlowView['sourceReviewStatus'] & Widget;
    readonly technicalText: Widget;
}

interface Harness {
    readonly addButton: Widget;
    readonly applied: SourceActionPreview[];
    readonly details: TestWidgets;
    readonly failNextApply: (error: Error) => void;
    readonly focused: Set<TestRow>;
    readonly flow: ReturnType<typeof createSourceActionFlow<TestCancellable>>;
    readonly list: SourceListState<TestRow>;
    readonly refresh: (rows: readonly SourceRow[]) => void;
    readonly select: (row: SourceRow | null) => void;
    readonly selected: () => SourceRow | null;
    readonly status: Widget;
    readonly toasts: string[];
}

function source(uuid: string, mode: 'notify' | 'auto' = 'notify'): SourceRow {
    return Object.assign(sourceRow(mode), { uuid });
}

function createWidgets(): TestWidgets {
    return {
        detailAuto: new Widget(),
        detailNotify: new Widget(),
        detailPage: new Widget(),
        detailRemove: new Widget(),
        detailSummary: new Widget(),
        detailText: new Widget(),
        emptyGuidance: new Widget(),
        sourceCancel: new Widget(),
        sourceConfirm: new Widget(),
        sourceGroup: new Widget(),
        sourceReviewLabel: new Widget(),
        sourceReviewStatus: new Widget(),
        sourceTechnical: new Widget(),
        sourceTechnicalText: new Widget(),
        technicalText: new Widget(),
    };
}

function createFlowCallbacks(
    list: SourceListState<TestRow>,
    getSelected: () => SourceRow | null,
    toastMessages: string[],
    applied: SourceActionPreview[],
    failures: Error[],
): SourceFlowCallbacks<TestCancellable> {
    return {
        applyAction: (reviewed) => {
            applied.push(reviewed);
            const failure = failures.shift();
            if (failure !== undefined) {
                return Promise.reject(failure);
            }
            return Promise.resolve(result(reviewed.action));
        },
        clearInstallReview: noOperation,
        isBusy: () => false,
        isClosed: () => false,
        latestListRow: getSelected,
        operationKind: () => null,
        previewAction: (_uuid, action) => Promise.resolve(preview({ action })),
        requestPop: noOperation,
        requestRefresh: noOperation,
        resultTitle: (uuid) => uuid,
        runExclusive: (_kind, action) => action(testCancellable()),
        showToast: (title) => {
            toastMessages.push(title);
        },
        snapshotFor: (uuid) => {
            const current = list.sourceLookup.get(uuid);
            return current === undefined ? undefined : sourceSnapshot(current);
        },
    };
}

function setup(initial: readonly SourceRow[] = [source('example@example.test')]): Harness {
    const details = createWidgets();
    const list = new SourceListState<TestRow>();
    const focused = new Set<TestRow>();
    const addButton = new Widget();
    const status = new Widget();
    const toasts: string[] = [];
    const applied: SourceActionPreview[] = [];
    const failures: Error[] = [];
    let selected: SourceRow | null = initial[0] ?? null;
    const flow = createSourceActionFlow(
        details,
        createFlowCallbacks(list, () => selected, toasts, applied, failures),
    );
    const listPort: Omit<SourceListPort<TestRow>, 'isFocused'> = {
        add: (row) => {
            row.set_visible(true);
        },
        create: () => new Widget(),
        remove: (row) => {
            row.set_visible(false);
        },
    };
    const callbacks = {
        captureFocusMatcher: () => (row: TestRow) => focused.has(row),
        getSelectedSource: () => selected,
        setSelectedSource: (value: SourceRow | null) => {
            selected = value;
        },
    };
    const refresh = (rows: readonly SourceRow[]): void => {
        reconcilePreferencesRefresh(
            rows,
            {
                addButton,
                detailAuto: details.detailAuto,
                detailNotify: details.detailNotify,
                detailPage: details.detailPage,
                detailRemove: details.detailRemove,
                detailSummary: details.detailSummary,
                detailText: details.detailText,
                emptyGuidance: details.emptyGuidance,
                list: listPort,
                status,
                technicalText: details.technicalText,
            },
            callbacks,
            { sourceFlow: flow, sourceList: list },
        );
    };
    refresh(initial);
    return {
        addButton,
        applied,
        details,
        failNextApply: (error) => {
            failures.push(error);
        },
        flow,
        focused,
        list,
        refresh,
        select: (row) => {
            selected = row;
        },
        selected: () => selected,
        status,
        toasts,
    };
}
await test('refresh retains selection identity and updates detail widgets from the latest row', () => {
    const h = setup();
    const updated = source('example@example.test', 'auto');
    h.refresh([updated]);
    assert.equal(h.selected(), updated);
    assert.equal(h.details.detailPage.title, 'Example');
    assert.equal(h.details.detailText.label, '1.0 · Automatic updates');
    assert.match(h.details.technicalText.label, /Mode: Automatic updates/u);
});
await test('delayed refresh uses selection current at completion', async () => {
    const h = setup();
    const pendingRows = Promise.resolve([
        Object.assign(source('new@example.test', 'auto'), { display_name: 'New' }),
    ]);
    h.select(source('new@example.test'));
    h.refresh(await pendingRows);
    assert.equal(h.selected()?.uuid, 'new@example.test');
    assert.equal(h.details.detailSummary.title, 'New');
});
await test('changed or deleted review is cleared before controls synchronize', async () => {
    const h = setup();
    await h.flow.begin(h.selected(), 'auto');
    const changed = source('example@example.test', 'auto');
    h.refresh([changed]);
    assert.equal(h.flow.reviewed, null);
    assert.equal(
        h.details.sourceReviewStatus.get_label(),
        'Source changed or is no longer tracked since review. Review the action again; nothing was applied.',
    );
    await h.flow.begin(changed, 'notify');
    h.refresh([]);
    assert.equal(h.selected(), null);
    assert.equal(h.flow.reviewed, null);
    assert.equal(
        h.details.detailText.label,
        'This source is no longer tracked. Return to the extension list.',
    );
    assert.equal(h.details.detailNotify.sensitive, false);
});

await test('stale review snapshot invalidation does not apply the action', async () => {
    const h = setup();
    await h.flow.begin(h.selected(), 'auto');
    h.refresh([source('example@example.test', 'auto')]);
    assert.equal(h.flow.reviewed, null);
    await h.flow.apply();
    assert.equal(h.applied.length, 0);
    assert.equal(
        h.details.sourceReviewStatus.get_label(),
        'Choose a source action and review it before confirming.',
    );
});

await test('success result survives its refresh and removed-row focus moves to the retained row', async () => {
    const h = setup([source('one@example.test'), source('two@example.test')]);
    const [, removed] = h.list.rows;
    assert.ok(removed);
    h.focused.add(removed);
    await h.flow.begin(h.selected(), 'auto');
    await h.flow.apply();
    h.refresh([source('one@example.test')]);
    assert.match(h.flow.resultMessage ?? '', /^Automatic mode set/u);
    assert.match(h.details.sourceReviewStatus.get_label(), /^Automatic mode set/u);
    assert.equal(h.toasts.length, 1);
    assert.equal(h.status.label, '1 tracked extension');
    assert.equal(h.list.rows[0]?.focused, true);
    h.failNextApply(new Error('socket closed'));
    await h.flow.begin(h.selected(), 'remove');
    await h.flow.apply();
    const uncertainResult = h.flow.resultMessage;
    assert.match(uncertainResult ?? '', /^Could not confirm source action/u);
    h.refresh([source('one@example.test')]);
    assert.equal(h.flow.resultMessage, uncertainResult);
    assert.match(h.details.sourceReviewStatus.get_label(), /^Could not confirm source action/u);
});
