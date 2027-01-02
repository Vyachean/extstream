import type Gio from 'gi://Gio';
import type { SourceRow } from './client-views.js';
import {
    applyInstall,
    applySourceAction,
    isValidRepositoryUrl,
    previewInstall,
    previewSourceAction,
} from './client.js';
import type { SourceAction } from './client-review.js';
import { installPreviewDetails, normalizeUrl, plain } from './preferences-presentation.js';
import { createAddReviewView } from './preferences-add-view.js';
import { createOverviewView } from './preferences-overview.js';
import { createSourceDetailsView } from './preferences-source-view.js';
import type { OperationKind, PreferencesOperation } from './preferences-operation.js';
import { createInstallReviewFlow, type InstallReviewFlow } from './preferences-install-flow.js';
import { createSourceActionFlow, type SourceActionFlow } from './preferences-source-flow.js';
import {
    createPreferencesUIControlPorts,
    handlePreferencesUrlChanged,
    openAddReview,
} from './preferences-ui-controls.js';
import { ignoreCompletion, type PreferencesUIRootPort } from './preferences-ui-lifecycle.js';

export interface PreferencesUICompositionCallbacks {
    readonly operation: PreferencesOperation<Gio.Cancellable>;
    readonly isBusy: () => boolean;
    readonly isClosed: () => boolean;
    readonly isCurrentOwner: () => boolean;
    readonly latestListRow: () => SourceRow | null;
    readonly operationKind: () => OperationKind | null;
    readonly selectedSource: () => SourceRow | null;
    readonly runExclusive: (
        kind: OperationKind,
        action: (cancellable: Gio.Cancellable) => Promise<void>,
    ) => Promise<void>;
    readonly onAdd: () => void;
    readonly onCancelRead: (message: string) => void;
    readonly onOpen: (row: SourceRow) => void;
    readonly onRefresh: () => void;
    readonly onUrlChanged: () => void;
    readonly onApply: () => void;
    readonly onPreviewInstall: () => void;
    readonly onChoiceChanged: () => void;
    readonly onCancelReview: () => void;
    readonly onAdded: () => void;
    readonly onApplyError: (error: unknown) => void;
    readonly onBeginSourceAction: (action: SourceAction) => void;
    readonly onConfirmSourceAction: () => void;
    readonly onCancelSourceAction: () => void;
    readonly onPreviewSourceCancel: () => void;
    readonly onClearInstallReview: (message: string) => void;
    readonly onClearSourceReview: (message: string) => void;
    readonly onSourceResult: (uuid: string) => string;
    readonly onSourceToast: (title: string) => void;
    readonly onSourceSnapshot: (uuid: string) => string | undefined;
}

export interface PreferencesUIComposition {
    readonly overviewView: ReturnType<typeof createOverviewView>;
    readonly addView: ReturnType<typeof createAddReviewView>;
    readonly sourceDetailsView: ReturnType<typeof createSourceDetailsView>;
    readonly installReview: InstallReviewFlow;
    readonly sourceFlow: SourceActionFlow;
}

function createInstallReview(
    addView: ReturnType<typeof createAddReviewView>,
    callbacks: PreferencesUICompositionCallbacks,
    executable: string,
): InstallReviewFlow {
    return createInstallReviewFlow<Gio.Cancellable>(addView, {
        applyInstall: (reviewed, mode, cancellable) =>
            applyInstall(executable, reviewed, mode, cancellable),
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

function createSourceFlow(
    view: ReturnType<typeof createSourceDetailsView>,
    callbacks: PreferencesUICompositionCallbacks,
    executable: string,
): SourceActionFlow {
    return createSourceActionFlow<Gio.Cancellable>(view, {
        applyAction: (reviewed, cancellable) =>
            applySourceAction(executable, reviewed, cancellable),
        clearInstallReview: callbacks.onClearInstallReview,
        isBusy: callbacks.isBusy,
        isClosed: () => callbacks.isClosed() || !callbacks.isCurrentOwner(),
        latestListRow: callbacks.latestListRow,
        operationKind: callbacks.operationKind,
        previewAction: (uuid, action, cancellable) =>
            previewSourceAction(executable, uuid, action, cancellable),
        requestPop: callbacks.operation.requestPop.bind(callbacks.operation),
        requestRefresh: callbacks.operation.requestRefresh.bind(callbacks.operation),
        resultTitle: callbacks.onSourceResult,
        runExclusive: callbacks.runExclusive,
        showToast: callbacks.onSourceToast,
        snapshotFor: callbacks.onSourceSnapshot,
    });
}

function cancelActiveRead(callbacks: PreferencesUICompositionCallbacks): void {
    const kind = callbacks.operationKind();
    if (kind === 'preview') {
        callbacks.onCancelRead('Preview cancelled. No source was added.');
    } else if (kind === 'source-preview') {
        callbacks.onCancelRead('Source preview cancelled. No source action was applied.');
    } else if (kind === 'refresh') {
        callbacks.onCancelRead('Refresh cancelled. Existing source rows are unchanged.');
    }
}

export function createPreferencesUIComposition(
    callbacks: PreferencesUICompositionCallbacks,
    executable: string,
): PreferencesUIComposition {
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

type RootStateCallbacks = Pick<
    PreferencesUICompositionCallbacks,
    | 'operation'
    | 'isBusy'
    | 'isClosed'
    | 'isCurrentOwner'
    | 'latestListRow'
    | 'operationKind'
    | 'runExclusive'
    | 'selectedSource'
>;

type RootInstallCallbacks = Pick<
    PreferencesUICompositionCallbacks,
    | 'onAdded'
    | 'onApply'
    | 'onApplyError'
    | 'onCancelReview'
    | 'onClearInstallReview'
    | 'onPreviewInstall'
>;

type RootSourceCallbacks = Pick<
    PreferencesUICompositionCallbacks,
    | 'onBeginSourceAction'
    | 'onCancelSourceAction'
    | 'onChoiceChanged'
    | 'onClearSourceReview'
    | 'onConfirmSourceAction'
    | 'onOpen'
    | 'onPreviewSourceCancel'
    | 'onSourceResult'
    | 'onSourceSnapshot'
    | 'onSourceToast'
>;

function rootStateCallbacks(root: PreferencesUIRootPort): RootStateCallbacks {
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
        runExclusive: (
            kind: OperationKind,
            action: (cancellable: Gio.Cancellable) => Promise<void>,
        ) => root.exclusive(kind, action),
        selectedSource: () => root.selectedSource,
    };
}

function rootInstallCallbacks(root: PreferencesUIRootPort): RootInstallCallbacks {
    return {
        onAdded: () => {
            root.operation.requestPop();
            root.showToast('Extension added');
            root.operation.requestRefresh();
        },
        onApply: () => {
            ignoreCompletion(root.applyInstall());
        },
        onApplyError: (error: unknown) => {
            root.handleApplyError(error);
        },
        onCancelReview: () => {
            root.clearReview('Review cancelled. No source was added.');
        },
        onClearInstallReview: (message: string) => {
            root.clearReview(message);
        },
        onPreviewInstall: () => {
            ignoreCompletion(root.previewInstall());
        },
    };
}

function rootSourceCallbacks(root: PreferencesUIRootPort): RootSourceCallbacks {
    return {
        onBeginSourceAction: (action: SourceAction) => {
            ignoreCompletion(root.sourceFlow.begin(root.selectedSource, action));
        },
        onCancelSourceAction: () => {
            root.sourceFlow.clear('Source review cancelled. No source action was applied.');
        },
        onChoiceChanged: () => {
            root.syncApplySensitive();
        },
        onClearSourceReview: (message: string) => {
            root.sourceFlow.clear(message);
        },
        onConfirmSourceAction: () => {
            ignoreCompletion(root.sourceFlow.apply());
        },
        onOpen: (row: SourceRow) => {
            root.openSource(row);
        },
        onPreviewSourceCancel: () => {
            root.cancelRead('Source action preview cancelled. No action was applied.');
        },
        onSourceResult: (uuid: string) => root.sourceResultTitle(uuid),
        onSourceSnapshot: (uuid: string) => root.snapshots.get(uuid),
        onSourceToast: (title: string) => {
            root.showToast(title);
        },
    };
}

function rootControlCallbacks(root: PreferencesUIRootPort): PreferencesUICompositionCallbacks {
    return Object.assign(
        rootStateCallbacks(root),
        rootInstallCallbacks(root),
        rootSourceCallbacks(root),
        {
            onAdd: () => {
                openAddReview(
                    createPreferencesUIControlPorts(root),
                    root.activeSubpage,
                    root.applying,
                    (message) => {
                        root.clearReview(message);
                    },
                );
            },
            onCancelRead: (message: string) => {
                root.cancelRead(message);
            },
            onRefresh: () => {
                ignoreCompletion(root.refresh());
            },
            onUrlChanged: () => {
                handlePreferencesUrlChanged(
                    root.sourceFlow,
                    root.sourceFlow.reviewed,
                    () => {
                        root.installReview.invalidate();
                    },
                    () => {
                        root.installReview.syncPreviewButton();
                    },
                );
            },
        },
    );
}

export function composePreferencesUIRoot(
    root: PreferencesUIRootPort,
    executable: string,
): PreferencesUIComposition {
    return createPreferencesUIComposition(rootControlCallbacks(root), executable);
}
