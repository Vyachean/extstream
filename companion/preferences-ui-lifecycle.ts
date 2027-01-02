import type Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import type { SourceRow } from './client-views.js';
import type { OperationKind, PreferencesOperation } from './preferences-operation.js';
import type { createOverviewView } from './preferences-overview.js';
import type { createAddReviewView } from './preferences-add-view.js';
import type { createSourceDetailsView } from './preferences-source-view.js';
import type { InstallReviewFlow } from './preferences-install-flow.js';
import type { SourceActionFlow } from './preferences-source-flow.js';
import type { SourceListState } from './preferences-source-list.js';
import {
    PreferencesWindowLifecycle,
    type PreferencesLifecycleCallbacks,
    type WindowLifecycleScheduler,
} from './preferences-window-lifecycle.js';

export interface PreferencesUIRootPort {
    // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 provides this preferences window.
    readonly window: Adw.PreferencesWindow;
    readonly operation: PreferencesOperation<Gio.Cancellable>;
    readonly isCurrentOwner: () => boolean;
    readonly applying: boolean;
    readonly cancellable: Gio.Cancellable | null;
    readonly busy: boolean;
    readonly closed: boolean;
    readonly operationKind: OperationKind | null;
    selectedSource: SourceRow | null;
    readonly sourceFlow: SourceActionFlow;
    readonly sourceList: SourceListState<Adw.ActionRow>;
    readonly installReview: InstallReviewFlow;
    readonly snapshots: ReadonlyMap<string, string>;
    readonly sourceRowsByUuid: ReadonlyMap<string, SourceRow>;
    readonly overviewView: ReturnType<typeof createOverviewView>;
    readonly addView: ReturnType<typeof createAddReviewView>;
    readonly sourceDetailsView: ReturnType<typeof createSourceDetailsView>;
    readonly sourceResultTitle: (uuid: string) => string;
    readonly lifecycle: PreferencesWindowLifecycle<Gio.Cancellable>;
    activeSubpage: Adw.NavigationPage | null;
    shownSubpage: Adw.NavigationPage | null;
    cancelRead: (message: string) => void;
    clearReview: (message: string) => void;
    exclusive: (
        kind: OperationKind,
        action: (cancellable: Gio.Cancellable) => Promise<void>,
    ) => Promise<void>;
    handleApplyError: (error: unknown) => void;
    openSource: (row: SourceRow) => void;
    previewInstall: () => Promise<void>;
    applyInstall: () => Promise<void>;
    refresh: () => Promise<void>;
    showToast: (title: string) => void;
    syncApplySensitive: () => void;
    setBusy: (busy: boolean) => void;
    popSubpage: () => boolean;
    leaveSubpage: (page: Adw.NavigationPage) => void;
}

export function ignoreCompletion(promise: Promise<void>): void {
    // oxlint-disable-next-line eslint/no-void -- preserve deliberate fire-and-forget UI actions.
    void promise;
}

export function connectRootNavigation(root: PreferencesUIRootPort): void {
    for (const page of [root.addView.navigationPage, root.sourceDetailsView.navigationPage]) {
        page.connect('showing', () => {
            root.activeSubpage = page;
        });
        page.connect('shown', () => {
            root.shownSubpage = page;
        });
        page.connect('hiding', () => {
            if (root.activeSubpage === page) {
                root.activeSubpage = null;
            }
            root.leaveSubpage(page);
        });
        page.connect('hidden', () => {
            if (root.shownSubpage === page) {
                root.shownSubpage = null;
            }
        });
    }
}

function lifecycleCallbacks(
    root: PreferencesUIRootPort,
): PreferencesLifecycleCallbacks<Gio.Cancellable> {
    return {
        createCancellable: () => new Gio.Cancellable(),
        isCurrent: root.isCurrentOwner,
        onCloseRefused: () => {
            root.overviewView.status.set_label(
                'An operation is still running. Wait for its result before closing this window.',
            );
        },
        onDropReview: () => {
            root.sourceFlow.dropReview();
        },
        onPop: () => {
            root.popSubpage();
        },
        onRefresh: () => {
            ignoreCompletion(root.refresh());
        },
        onSetBusy: (busy) => {
            root.setBusy(busy);
        },
        onShowApplyStatus: () => {
            root.addView.reviewStatus.set_label(
                'Installation in progress. Waiting for the result; do not close this window until it finishes.',
            );
            root.addView.reviewStatus.set_visible(true);
        },
    };
}

function lifecycleScheduler(): WindowLifecycleScheduler {
    return {
        idle_add: (callback) => GLib.idle_add(GLib.PRIORITY_DEFAULT, callback),
        remove: (sourceId) => {
            GLib.Source.remove(sourceId);
        },
        timeout_add_seconds: (seconds, callback) =>
            GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, seconds, callback),
    };
}

export function connectRootLifecycle(
    root: PreferencesUIRootPort,
): PreferencesWindowLifecycle<Gio.Cancellable> {
    const callbacks = lifecycleCallbacks(root);
    const lifecycle = new PreferencesWindowLifecycle<Gio.Cancellable>(root.operation, {
        createCancellable: callbacks.createCancellable,
        isCurrent: callbacks.isCurrent,
        onCloseRefused: callbacks.onCloseRefused,
        onDropReview: callbacks.onDropReview,
        onPop: callbacks.onPop,
        onRefresh: callbacks.onRefresh,
        onSetBusy: callbacks.onSetBusy,
        onShowApplyStatus: callbacks.onShowApplyStatus,
        pages: [root.addView.navigationPage, root.sourceDetailsView.navigationPage],
        scheduler: lifecycleScheduler(),
        window: root.window,
    });
    root.window.connect('close-request', () => lifecycle.handleCloseRequest());
    return lifecycle;
}
