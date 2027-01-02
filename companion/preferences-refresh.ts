import {
    sourceSummary,
    sourceTechnicalDetails,
    sourceTitle,
    type SourceRow,
} from './client-views.js';
import { sourceSnapshot } from './preferences-presentation.js';
import type { SourceActionFlow } from './preferences-source-flow.js';
import type {
    SourceListFocusable,
    SourceListRow,
    SourceListPort,
    SourceListState,
} from './preferences-source-list.js';

export interface RefreshLabelPort {
    readonly set_label: (value: string) => void;
    readonly set_visible: (value: boolean) => void;
}

export interface RefreshTitlePort {
    readonly set_title: (value: string) => void;
}

export interface RefreshSensitivePort {
    readonly set_sensitive: (value: boolean) => void;
}

export interface PreferencesRefreshView<Row extends SourceListRow> {
    readonly addButton: SourceListFocusable;
    readonly detailAuto: RefreshSensitivePort;
    readonly detailNotify: RefreshSensitivePort;
    readonly detailRemove: RefreshSensitivePort;
    readonly detailPage: RefreshTitlePort;
    readonly detailSummary: RefreshTitlePort;
    readonly detailText: RefreshLabelPort;
    readonly emptyGuidance: Pick<RefreshLabelPort, 'set_visible'>;
    readonly list: Omit<SourceListPort<Row>, 'isFocused'>;
    readonly status: RefreshLabelPort;
    readonly technicalText: Pick<RefreshLabelPort, 'set_label'>;
}

export interface PreferencesRefreshCallbacks<Row extends SourceListRow> {
    readonly captureFocusMatcher: () => (row: Row) => boolean;
    readonly getSelectedSource: () => SourceRow | null;
    readonly setSelectedSource: (source: SourceRow | null) => void;
}

export interface PreferencesRefreshState<Row extends SourceListRow> {
    readonly sourceFlow: SourceActionFlow;
    readonly sourceList: SourceListState<Row>;
}

export interface PreferencesRefreshOverviewBundle {
    readonly addButton: SourceListFocusable;
    readonly emptyGuidance: Pick<RefreshLabelPort, 'set_visible'>;
    readonly status: RefreshLabelPort;
}

export interface PreferencesRefreshDetailsBundle {
    readonly detailAuto: RefreshSensitivePort;
    readonly detailNotify: RefreshSensitivePort;
    readonly detailRemove: RefreshSensitivePort;
    readonly detailSummary: RefreshTitlePort;
    readonly detailText: RefreshLabelPort;
    readonly navigationPage: RefreshTitlePort;
    readonly technicalText: Pick<RefreshLabelPort, 'set_label'>;
}

export function createPreferencesRefreshView<Row extends SourceListRow>(
    overview: PreferencesRefreshOverviewBundle,
    details: PreferencesRefreshDetailsBundle,
    list: Omit<SourceListPort<Row>, 'isFocused'>,
): PreferencesRefreshView<Row> {
    return {
        addButton: overview.addButton,
        detailAuto: details.detailAuto,
        detailNotify: details.detailNotify,
        detailPage: details.navigationPage,
        detailRemove: details.detailRemove,
        detailSummary: details.detailSummary,
        detailText: details.detailText,
        emptyGuidance: overview.emptyGuidance,
        list,
        status: overview.status,
        technicalText: details.technicalText,
    };
}

const NO_REVIEW_INDEX = -1;

interface ReviewSnapshot {
    readonly index: number;
    readonly keep: boolean;
    readonly reviewed: SourceActionFlow['reviewed'];
}

function reviewSnapshot(rows: readonly SourceRow[], flow: SourceActionFlow): ReviewSnapshot {
    const { reviewed, reviewedSnapshot } = flow;
    const index =
        reviewed === null ? NO_REVIEW_INDEX : rows.findIndex((row) => row.uuid === reviewed.uuid);
    const candidate = rows[index];
    return {
        index,
        keep: candidate !== undefined && sourceSnapshot(candidate) === reviewedSnapshot,
        reviewed,
    };
}

function updateSelectedSource<Row extends SourceListRow>(
    view: PreferencesRefreshView<Row>,
    callbacks: PreferencesRefreshCallbacks<Row>,
    state: PreferencesRefreshState<Row>,
    selectedSource: SourceRow | null,
    reviewed: ReviewSnapshot['reviewed'],
    previousSelectedSnapshot: string | undefined,
): void {
    if (selectedSource === null) {
        return;
    }
    const selected = state.sourceList.sourceLookup.get(selectedSource.uuid);
    if (selected === undefined) {
        callbacks.setSelectedSource(null);
        view.detailText.set_label(
            'This source is no longer tracked. Return to the extension list.',
        );
        state.sourceFlow.clear(state.sourceFlow.resultMessage ?? '');
        view.detailNotify.set_sensitive(false);
        view.detailAuto.set_sensitive(false);
        view.detailRemove.set_sensitive(false);
        return;
    }
    callbacks.setSelectedSource(selected);
    const currentSelection = callbacks.getSelectedSource();
    if (currentSelection?.uuid !== selected.uuid) {
        return;
    }
    const title = sourceTitle(currentSelection);
    view.detailSummary.set_title(title);
    view.detailPage.set_title(title);
    view.detailText.set_label(sourceSummary(currentSelection));
    view.technicalText.set_label(sourceTechnicalDetails(currentSelection));
    if (
        reviewed === null &&
        state.sourceFlow.resultMessage === null &&
        previousSelectedSnapshot !== state.sourceList.sourceSnapshots.get(currentSelection.uuid)
    ) {
        state.sourceFlow.clear('');
    }
}

function updateReviewSelection<Row extends SourceListRow>(
    rows: readonly SourceRow[],
    review: ReviewSnapshot,
    callbacks: PreferencesRefreshCallbacks<Row>,
    flow: SourceActionFlow,
): void {
    if (review.reviewed === null) {
        return;
    }
    const selected = review.keep ? rows[review.index] : undefined;
    if (selected !== undefined) {
        callbacks.setSelectedSource(selected);
        return;
    }
    flow.clear(
        'Source changed or is no longer tracked since review. Review the action again; nothing was applied.',
    );
}

function updateOverview<Row extends SourceListRow>(
    rows: readonly SourceRow[],
    view: PreferencesRefreshView<Row>,
    callbacks: PreferencesRefreshCallbacks<Row>,
    flow: SourceActionFlow,
): void {
    const count = rows.length;
    view.status.set_label(
        count === 0 ? '' : `${count} tracked ${count === 1 ? 'extension' : 'extensions'}`,
    );
    view.status.set_visible(count > 0);
    view.emptyGuidance.set_visible(count === 0);
    if (flow.resultMessage !== null && callbacks.getSelectedSource() === null) {
        view.status.set_label(flow.resultMessage);
        view.status.set_visible(true);
    }
}

export function reconcilePreferencesRefresh<Row extends SourceListRow>(
    rows: readonly SourceRow[],
    view: PreferencesRefreshView<Row>,
    callbacks: PreferencesRefreshCallbacks<Row>,
    state: PreferencesRefreshState<Row>,
): void {
    const previousListSnapshot = state.sourceList.fingerprint();
    const nextListSnapshot = JSON.stringify(
        rows.map((row) => sourceSnapshot(row)).toSorted((left, right) => left.localeCompare(right)),
    );
    state.sourceFlow.completeListRefresh(previousListSnapshot !== nextListSnapshot);

    // Capture review and selection snapshots before the existing list owner reconciles.
    const review = reviewSnapshot(rows, state.sourceFlow);
    const selectedSource = callbacks.getSelectedSource();
    const selectedUuid = selectedSource?.uuid;
    const previousSelectedSnapshot =
        selectedUuid === undefined ? undefined : state.sourceList.sourceSnapshots.get(selectedUuid);
    const isFocused = callbacks.captureFocusMatcher();
    const listChange = state.sourceList.reconcile(
        rows,
        {
            add: view.list.add,
            create: view.list.create,
            isFocused,
            remove: view.list.remove,
        },
        sourceTitle,
        sourceSummary,
    );
    if (
        listChange.previousFingerprint !== previousListSnapshot ||
        listChange.nextFingerprint !== nextListSnapshot
    ) {
        throw new Error('Tracked source list fingerprint changed during refresh.');
    }
    updateSelectedSource(
        view,
        callbacks,
        state,
        selectedSource,
        review.reviewed,
        previousSelectedSnapshot,
    );
    updateReviewSelection(rows, review, callbacks, state.sourceFlow);
    updateOverview(rows, view, callbacks, state.sourceFlow);
    if (listChange.removedFocusIndex >= 0) {
        state.sourceList.focusFallback(listChange.removedFocusIndex, view.addButton).grab_focus();
    }
    state.sourceFlow.syncControls();
}
