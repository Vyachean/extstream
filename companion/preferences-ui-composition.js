import { applyInstall, applySourceAction, isValidRepositoryUrl, previewInstall, previewSourceAction, } from './client.js';
import { installPreviewDetails, normalizeUrl, plain } from './preferences-presentation.js';
import { createAddReviewView } from './preferences-add-view.js';
import { createOverviewView } from './preferences-overview.js';
import { createSourceDetailsView } from './preferences-source-view.js';
import { createInstallReviewFlow } from './preferences-install-flow.js';
import { createSourceActionFlow } from './preferences-source-flow.js';
import { createPreferencesUIControlPorts, handlePreferencesUrlChanged, openAddReview, } from './preferences-ui-controls.js';
import { ignoreCompletion } from './preferences-ui-lifecycle.js';
function createInstallReview(addView, callbacks, executable) {
    return createInstallReviewFlow(addView, {
        applyInstall: (reviewed, mode, cancellable) => applyInstall(executable, reviewed, mode, cancellable),
        clearSourceReview: callbacks.onClearSourceReview,
        isBusy: callbacks.isBusy,
        isClosed: () => callbacks.isClosed() || !callbacks.isCurrentOwner(),
        isValidRepositoryUrl,
        normalizeUrl,
        onAdded: callbacks.onAdded,
        onApplyError: callbacks.onApplyError,
        onPreview: (url, cancellable) => previewInstall(executable, url, cancellable),
        plain,
        reviewDetails: installPreviewDetails,
        runExclusive: callbacks.runExclusive,
    });
}
function createSourceFlow(view, callbacks, executable) {
    return createSourceActionFlow(view, {
        applyAction: (reviewed, cancellable) => applySourceAction(executable, reviewed, cancellable),
        clearInstallReview: callbacks.onClearInstallReview,
        isBusy: callbacks.isBusy,
        isClosed: () => callbacks.isClosed() || !callbacks.isCurrentOwner(),
        latestListRow: callbacks.latestListRow,
        operationKind: callbacks.operationKind,
        previewAction: (uuid, action, cancellable) => previewSourceAction(executable, uuid, action, cancellable),
        requestPop: callbacks.operation.requestPop.bind(callbacks.operation),
        requestRefresh: callbacks.operation.requestRefresh.bind(callbacks.operation),
        resultTitle: callbacks.onSourceResult,
        runExclusive: callbacks.runExclusive,
        showToast: callbacks.onSourceToast,
        snapshotFor: callbacks.onSourceSnapshot,
    });
}
function cancelActiveRead(callbacks) {
    const kind = callbacks.operationKind();
    if (kind === 'preview') {
        callbacks.onCancelRead('Preview cancelled. No source was added.');
    }
    else if (kind === 'source-preview') {
        callbacks.onCancelRead('Source preview cancelled. No source action was applied.');
    }
    else if (kind === 'refresh') {
        callbacks.onCancelRead('Refresh cancelled. Existing source rows are unchanged.');
    }
}
export function createPreferencesUIComposition(callbacks, executable) {
    const overviewView = createOverviewView({
        onAdd: callbacks.onAdd,
        onCancel: () => {
            cancelActiveRead(callbacks);
        },
        onOpen: callbacks.onOpen,
        onRefresh: callbacks.onRefresh,
    });
    const addView = createAddReviewView({
        onApply: callbacks.onApply,
        onCancelPreview: () => {
            callbacks.onCancelRead('Preview cancelled. No source was added.');
        },
        onCancelReview: callbacks.onCancelReview,
        onChoiceChanged: callbacks.onChoiceChanged,
        onPreview: callbacks.onPreviewInstall,
        onUrlChanged: callbacks.onUrlChanged,
    });
    const installReview = createInstallReview(addView, callbacks, executable);
    const sourceDetailsView = createSourceDetailsView({
        onAction: callbacks.onBeginSourceAction,
        onCancel: callbacks.onCancelSourceAction,
        onCancelPreview: callbacks.onPreviewSourceCancel,
        onConfirm: callbacks.onConfirmSourceAction,
    });
    const sourceFlow = createSourceFlow(sourceDetailsView, callbacks, executable);
    installReview.syncPreviewButton();
    return { addView, installReview, overviewView, sourceDetailsView, sourceFlow };
}
function rootStateCallbacks(root) {
    return {
        isBusy: () => root.busy,
        isClosed: () => root.closed,
        isCurrentOwner: root.isCurrentOwner,
        latestListRow: () => {
            const uuid = root.selectedSource?.uuid;
            return uuid === undefined ? null : (root.sourceRowsByUuid.get(uuid) ?? null);
        },
        operation: root.operation,
        operationKind: () => root.operationKind,
        runExclusive: (kind, action) => root.exclusive(kind, action),
        selectedSource: () => root.selectedSource,
    };
}
function rootInstallCallbacks(root) {
    return {
        onAdded: () => {
            root.operation.requestPop();
            root.showToast('Extension added');
            root.operation.requestRefresh();
        },
        onApply: () => {
            ignoreCompletion(root.applyInstall());
        },
        onApplyError: (error) => {
            root.handleApplyError(error);
        },
        onCancelReview: () => {
            root.clearReview('Review cancelled. No source was added.');
        },
        onClearInstallReview: (message) => {
            root.clearReview(message);
        },
        onPreviewInstall: () => {
            ignoreCompletion(root.previewInstall());
        },
    };
}
function rootSourceCallbacks(root) {
    return {
        onBeginSourceAction: (action) => {
            ignoreCompletion(root.sourceFlow.begin(root.selectedSource, action));
        },
        onCancelSourceAction: () => {
            root.sourceFlow.clear('Source review cancelled. No source action was applied.');
        },
        onChoiceChanged: () => {
            root.syncApplySensitive();
        },
        onClearSourceReview: (message) => {
            root.sourceFlow.clear(message);
        },
        onConfirmSourceAction: () => {
            ignoreCompletion(root.sourceFlow.apply());
        },
        onOpen: (row) => {
            root.openSource(row);
        },
        onPreviewSourceCancel: () => {
            root.cancelRead('Source action preview cancelled. No action was applied.');
        },
        onSourceResult: (uuid) => root.sourceResultTitle(uuid),
        onSourceSnapshot: (uuid) => root.snapshots.get(uuid),
        onSourceToast: (title) => {
            root.showToast(title);
        },
    };
}
function rootControlCallbacks(root) {
    return Object.assign(rootStateCallbacks(root), rootInstallCallbacks(root), rootSourceCallbacks(root), {
        onAdd: () => {
            openAddReview(createPreferencesUIControlPorts(root), root.activeSubpage, root.applying, (message) => {
                root.clearReview(message);
            });
        },
        onCancelRead: (message) => {
            root.cancelRead(message);
        },
        onRefresh: () => {
            ignoreCompletion(root.refresh());
        },
        onUrlChanged: () => {
            handlePreferencesUrlChanged(root.sourceFlow, root.sourceFlow.reviewed, () => {
                root.installReview.invalidate();
            }, () => {
                root.installReview.syncPreviewButton();
            });
        },
    });
}
export function composePreferencesUIRoot(root, executable) {
    return createPreferencesUIComposition(rootControlCallbacks(root), executable);
}
