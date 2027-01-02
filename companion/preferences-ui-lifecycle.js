import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import { PreferencesWindowLifecycle, } from './preferences-window-lifecycle.js';
export function ignoreCompletion(promise) {
    // oxlint-disable-next-line eslint/no-void -- preserve deliberate fire-and-forget UI actions.
    void promise;
}
export function connectRootNavigation(root) {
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
function lifecycleCallbacks(root) {
    return {
        createCancellable: () => new Gio.Cancellable(),
        isCurrent: root.isCurrentOwner,
        onCloseRefused: () => {
            root.overviewView.status.set_label('An operation is still running. Wait for its result before closing this window.');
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
            root.addView.reviewStatus.set_label('Installation in progress. Waiting for the result; do not close this window until it finishes.');
            root.addView.reviewStatus.set_visible(true);
        },
    };
}
function lifecycleScheduler() {
    return {
        idle_add: (callback) => GLib.idle_add(GLib.PRIORITY_DEFAULT, callback),
        remove: (sourceId) => {
            GLib.Source.remove(sourceId);
        },
        timeout_add_seconds: (seconds, callback) => GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, seconds, callback),
    };
}
export function connectRootLifecycle(root) {
    const callbacks = lifecycleCallbacks(root);
    const lifecycle = new PreferencesWindowLifecycle(root.operation, {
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
