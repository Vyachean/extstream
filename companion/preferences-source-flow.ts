import type { SourceAction, SourceActionPreview, SourceActionResult } from './client-review.js';
import type { SourceRow } from './client-views.js';
import type {
    CancellablePort as OperationCancellablePort,
    OperationKind,
} from './preferences-operation.js';
import { sourceActionDone } from './preferences-presentation.js';
import {
    failureDetail,
    renderAlreadyUsing,
    renderChecking,
    renderChooseAction,
    renderCleared,
    renderControls,
    renderInProgress,
    renderMissing,
    renderPreview,
    renderPreviewError,
    renderRestricted,
    type SourceFlowView,
} from './preferences-source-review.js';

export interface CancellablePort extends OperationCancellablePort {
    readonly is_cancelled: () => boolean;
}

export interface SourceFlowCallbacks<T extends CancellablePort> {
    readonly applyAction: (
        preview: SourceActionPreview,
        cancellable: T,
    ) => Promise<SourceActionResult>;
    readonly clearInstallReview: (message: string) => void;
    readonly isBusy: () => boolean;
    readonly isClosed: () => boolean;
    readonly latestListRow: () => SourceRow | null;
    readonly operationKind: () => OperationKind | null;
    readonly previewAction: (
        uuid: string,
        action: SourceAction,
        cancellable: T,
    ) => Promise<SourceActionPreview>;
    readonly requestPop: () => void;
    readonly requestRefresh: () => void;
    readonly resultTitle: (uuid: string) => string;
    readonly runExclusive: (
        kind: 'source-preview' | 'source-apply',
        action: (cancellable: T) => Promise<void>,
    ) => Promise<void>;
    readonly showToast: (title: string) => void;
    readonly snapshotFor: (uuid: string) => string | undefined;
}

interface FlowState {
    review: SourceActionPreview | null;
    reviewSnapshot: string | null;
    result: string | null;
    resultKind: 'success' | 'uncertain' | null;
    refreshPending: boolean;
}

function resetResult(state: FlowState): void {
    state.result = null;
    state.resultKind = null;
    state.refreshPending = false;
}

function dropReview(state: FlowState): void {
    state.review = null;
    state.reviewSnapshot = null;
}

function syncControls<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
    state: FlowState,
): void {
    renderControls(view, {
        busy: callbacks.isBusy(),
        kind: callbacks.operationKind(),
        listRow: callbacks.latestListRow(),
        reviewed: state.review,
    });
}

function clear<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
    state: FlowState,
    message: string,
): void {
    dropReview(state);
    renderCleared(view, message);
    syncControls(view, callbacks, state);
}

async function preview<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
    state: FlowState,
    uuid: string,
    action: SourceAction,
): Promise<void> {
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
        } catch (error) {
            if (!callbacks.isClosed() && !cancellable.is_cancelled()) {
                dropReview(state);
                renderPreviewError(
                    view,
                    `Source action preview refused or failed. No source was changed. ${failureDetail(error)}`,
                );
                syncControls(view, callbacks, state);
            }
        }
    });
}

async function begin<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
    state: FlowState,
    selected: SourceRow | null,
    action: SourceAction,
): Promise<void> {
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

function succeed<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
    state: FlowState,
    result: SourceActionResult,
): void {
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

function uncertain<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
    state: FlowState,
    error: unknown,
): void {
    const message = `Could not confirm source action. Do not retry automatically. ${failureDetail(error)}`;
    state.result = message;
    state.resultKind = 'uncertain';
    state.refreshPending = false;
    clear(view, callbacks, state, message);
    callbacks.showToast('Source action needs attention');
    callbacks.requestRefresh();
}

async function apply<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
    state: FlowState,
): Promise<void> {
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
        } catch (error) {
            if (callbacks.isClosed()) {
                return;
            }
            uncertain(view, callbacks, state, error);
        }
    });
}

function completeListRefresh(state: FlowState, listChanged: boolean): void {
    // A successful result survives the first refresh that follows it and expires on a later list change.
    if (
        state.resultKind === 'success' &&
        state.result !== null &&
        !state.refreshPending &&
        listChanged
    ) {
        resetResult(state);
    }
    state.refreshPending = false;
}

export function createSourceActionFlow<T extends CancellablePort>(
    view: SourceFlowView,
    callbacks: SourceFlowCallbacks<T>,
): SourceActionFlow {
    const state: FlowState = {
        refreshPending: false,
        result: null,
        resultKind: null,
        review: null,
        reviewSnapshot: null,
    };
    return {
        apply: () => apply(view, callbacks, state),
        begin: (selected: SourceRow | null, action: SourceAction) =>
            begin(view, callbacks, state, selected, action),
        clear: (message: string) => {
            clear(view, callbacks, state, message);
        },
        completeListRefresh: (listChanged: boolean) => {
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

export interface SourceActionFlow {
    readonly apply: () => Promise<void>;
    readonly begin: (selected: SourceRow | null, action: SourceAction) => Promise<void>;
    readonly clear: (message: string) => void;
    readonly completeListRefresh: (listChanged: boolean) => void;
    readonly dropReview: () => void;
    readonly prepareSelection: () => void;
    readonly resetResult: () => void;
    readonly resultMessage: string | null;
    readonly reviewed: SourceActionPreview | null;
    readonly reviewedSnapshot: string | null;
    readonly syncControls: () => void;
}
