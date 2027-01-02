import { sourceSummary, sourceTechnicalDetails, sourceTitle, } from './client-views.js';
import { sourceSnapshot } from './preferences-presentation.js';
export function createPreferencesRefreshView(overview, details, list) {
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
function reviewSnapshot(rows, flow) {
    const { reviewed, reviewedSnapshot } = flow;
    const index = reviewed === null ? NO_REVIEW_INDEX : rows.findIndex((row) => row.uuid === reviewed.uuid);
    const candidate = rows[index];
    return {
        index,
        keep: candidate !== undefined && sourceSnapshot(candidate) === reviewedSnapshot,
        reviewed,
    };
}
function updateSelectedSource(view, callbacks, state, selectedSource, reviewed, previousSelectedSnapshot) {
    if (selectedSource === null) {
        return;
    }
    const selected = state.sourceList.sourceLookup.get(selectedSource.uuid);
    if (selected === undefined) {
        callbacks.setSelectedSource(null);
        view.detailText.set_label('This source is no longer tracked. Return to the extension list.');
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
    if (reviewed === null &&
        state.sourceFlow.resultMessage === null &&
        previousSelectedSnapshot !== state.sourceList.sourceSnapshots.get(currentSelection.uuid)) {
        state.sourceFlow.clear('');
    }
}
function updateReviewSelection(rows, review, callbacks, flow) {
    if (review.reviewed === null) {
        return;
    }
    const selected = review.keep ? rows[review.index] : undefined;
    if (selected !== undefined) {
        callbacks.setSelectedSource(selected);
        return;
    }
    flow.clear('Source changed or is no longer tracked since review. Review the action again; nothing was applied.');
}
function updateOverview(rows, view, callbacks, flow) {
    const count = rows.length;
    view.status.set_label(count === 0 ? '' : `${count} tracked ${count === 1 ? 'extension' : 'extensions'}`);
    view.status.set_visible(count > 0);
    view.emptyGuidance.set_visible(count === 0);
    if (flow.resultMessage !== null && callbacks.getSelectedSource() === null) {
        view.status.set_label(flow.resultMessage);
        view.status.set_visible(true);
    }
}
export function reconcilePreferencesRefresh(rows, view, callbacks, state) {
    const previousListSnapshot = state.sourceList.fingerprint();
    const nextListSnapshot = JSON.stringify(rows.map((row) => sourceSnapshot(row)).toSorted((left, right) => left.localeCompare(right)));
    state.sourceFlow.completeListRefresh(previousListSnapshot !== nextListSnapshot);
    // Capture review and selection snapshots before the existing list owner reconciles.
    const review = reviewSnapshot(rows, state.sourceFlow);
    const selectedSource = callbacks.getSelectedSource();
    const selectedUuid = selectedSource?.uuid;
    const previousSelectedSnapshot = selectedUuid === undefined ? undefined : state.sourceList.sourceSnapshots.get(selectedUuid);
    const isFocused = callbacks.captureFocusMatcher();
    const listChange = state.sourceList.reconcile(rows, {
        add: view.list.add,
        create: view.list.create,
        isFocused,
        remove: view.list.remove,
    }, sourceTitle, sourceSummary);
    if (listChange.previousFingerprint !== previousListSnapshot ||
        listChange.nextFingerprint !== nextListSnapshot) {
        throw new Error('Tracked source list fingerprint changed during refresh.');
    }
    updateSelectedSource(view, callbacks, state, selectedSource, review.reviewed, previousSelectedSnapshot);
    updateReviewSelection(rows, review, callbacks, state.sourceFlow);
    updateOverview(rows, view, callbacks, state.sourceFlow);
    if (listChange.removedFocusIndex >= 0) {
        state.sourceList.focusFallback(listChange.removedFocusIndex, view.addButton).grab_focus();
    }
    state.sourceFlow.syncControls();
}
