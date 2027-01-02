import { sourceActionDone } from './preferences-presentation.js';
import { failureDetail, renderAlreadyUsing, renderChecking, renderChooseAction, renderCleared, renderControls, renderInProgress, renderMissing, renderPreview, renderPreviewError, renderRestricted, } from './preferences-source-review.js';
function resetResult(state) {
    state.result = null;
    state.resultKind = null;
    state.refreshPending = false;
}
function dropReview(state) {
    state.review = null;
    state.reviewSnapshot = null;
}
function syncControls(view, callbacks, state) {
    renderControls(view, {
        busy: callbacks.isBusy(),
        kind: callbacks.operationKind(),
        listRow: callbacks.latestListRow(),
        reviewed: state.review,
    });
}
function clear(view, callbacks, state, message) {
    dropReview(state);
    renderCleared(view, message);
    syncControls(view, callbacks, state);
}
async function preview(view, callbacks, state, uuid, action) {
    if (callbacks.isBusy() || callbacks.isClosed()) {
        return;
    }
    const snapshot = callbacks.snapshotFor(uuid);
    if (snapshot === undefined) {
        renderMissing(view);
        syncControls(view, callbacks, state);
        return;
    }
    resetResult(state);
    callbacks.clearInstallReview('');
    clear(view, callbacks, state, '');
    renderChecking(view, action);
    await callbacks.runExclusive('source-preview', async (cancellable) => {
        try {
            const previewed = await callbacks.previewAction(uuid, action, cancellable);
            if (callbacks.isClosed() || cancellable.is_cancelled()) {
                return;
            }
            state.review = previewed;
            state.reviewSnapshot = snapshot;
            renderPreview(view, previewed);
            syncControls(view, callbacks, state);
        }
        catch (error) {
            if (!callbacks.isClosed() && !cancellable.is_cancelled()) {
                dropReview(state);
                renderPreviewError(view, `Source action preview refused or failed. No source was changed. ${failureDetail(error)}`);
                syncControls(view, callbacks, state);
            }
        }
    });
}
async function begin(view, callbacks, state, selected, action) {
    if (callbacks.isClosed() || selected === null || callbacks.isBusy()) {
        return;
    }
    resetResult(state);
    if (action !== 'remove' && selected.mode === action) {
        clear(view, callbacks, state, '');
        renderAlreadyUsing(view, action);
        syncControls(view, callbacks, state);
        return;
    }
    await preview(view, callbacks, state, selected.uuid, action);
}
function succeed(view, callbacks, state, result) {
    const message = `${sourceActionDone(result.action)} for ${callbacks.resultTitle(result.uuid)}.`;
    state.result = message;
    state.resultKind = 'success';
    state.refreshPending = true;
    clear(view, callbacks, state, message);
    callbacks.showToast(message);
    if (result.action === 'remove') {
        callbacks.requestPop();
    }
    callbacks.requestRefresh();
}
function uncertain(view, callbacks, state, error) {
    const message = `Could not confirm source action. Do not retry automatically. ${failureDetail(error)}`;
    state.result = message;
    state.resultKind = 'uncertain';
    state.refreshPending = false;
    clear(view, callbacks, state, message);
    callbacks.showToast('Source action needs attention');
    callbacks.requestRefresh();
}
async function apply(view, callbacks, state) {
    // An inert or duplicate confirm event while an operation is running must not start another mutation.
    if (callbacks.isBusy() || callbacks.isClosed()) {
        return;
    }
    const reviewed = state.review;
    if (reviewed === null) {
        renderChooseAction(view);
        return;
    }
    if (reviewed.restrictions.length > 0) {
        renderRestricted(view, reviewed.restrictions);
        return;
    }
    await callbacks.runExclusive('source-apply', async (cancellable) => {
        renderInProgress(view);
        try {
            const result = await callbacks.applyAction(reviewed, cancellable);
            if (callbacks.isClosed()) {
                return;
            }
            succeed(view, callbacks, state, result);
        }
        catch (error) {
            if (callbacks.isClosed()) {
                return;
            }
            uncertain(view, callbacks, state, error);
        }
    });
}
function completeListRefresh(state, listChanged) {
    // A successful result survives the first refresh that follows it and expires on a later list change.
    if (state.resultKind === 'success' &&
        state.result !== null &&
        !state.refreshPending &&
        listChanged) {
        resetResult(state);
    }
    state.refreshPending = false;
}
export function createSourceActionFlow(view, callbacks) {
    const state = {
        refreshPending: false,
        result: null,
        resultKind: null,
        review: null,
        reviewSnapshot: null,
    };
    return {
        apply: () => apply(view, callbacks, state),
        begin: (selected, action) => begin(view, callbacks, state, selected, action),
        clear: (message) => {
            clear(view, callbacks, state, message);
        },
        completeListRefresh: (listChanged) => {
            completeListRefresh(state, listChanged);
        },
        dropReview: () => {
            dropReview(state);
        },
        prepareSelection: () => {
            resetResult(state);
            dropReview(state);
            view.sourceReviewLabel.set_label('');
            view.sourceReviewStatus.set_label('');
        },
        resetResult: () => {
            resetResult(state);
        },
        get resultMessage() {
            return state.result;
        },
        get reviewed() {
            return state.review;
        },
        get reviewedSnapshot() {
            return state.reviewSnapshot;
        },
        syncControls: () => {
            syncControls(view, callbacks, state);
        },
    };
}
