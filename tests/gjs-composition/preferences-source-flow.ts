// Compile-only composition with the GNOME 51 declarations. This project is typechecked, never emitted or run.
import Gio from 'gi://Gio';
import type { applySourceAction, previewSourceAction } from '../../companion/client.js';
import type { PreferencesOperation } from '../../companion/preferences-operation.js';
import {
    createSourceActionFlow,
    type SourceActionFlow,
} from '../../companion/preferences-source-flow.js';
import type { SourceDetailsView } from '../../companion/preferences-source-view.js';

/** @kniptypecheck Compile-only GNOME 51 type composition fixture. */
export interface ComposedHost {
    readonly clearInstallReview: (message: string) => void;
    readonly showToast: (title: string) => void;
}

/** @kniptypecheck Compile-only GNOME 51 type composition fixture. */
export function composeProduction(
    details: SourceDetailsView,
    client: {
        readonly applySourceAction: typeof applySourceAction;
        readonly previewSourceAction: typeof previewSourceAction;
    },
    operation: PreferencesOperation<Gio.Cancellable>,
    host: ComposedHost,
): SourceActionFlow {
    return createSourceActionFlow<Gio.Cancellable>(details, {
        applyAction: (reviewed, cancellable) =>
            client.applySourceAction('/bin/extstream', reviewed, cancellable),
        clearInstallReview: host.clearInstallReview,
        isBusy: () => operation.busy,
        isClosed: () => operation.isClosed,
        latestListRow: () => null,
        operationKind: () => operation.kind,
        previewAction: (uuid, action, cancellable) =>
            client.previewSourceAction('/bin/extstream', uuid, action, cancellable),
        requestPop: () => {
            operation.requestPop();
        },
        requestRefresh: () => {
            operation.requestRefresh();
        },
        resultTitle: (uuid) => uuid,
        runExclusive: async (kind, action) => {
            const cancellable = new Gio.Cancellable();
            const token = operation.begin(kind, cancellable);
            if (token === null) {
                return;
            }
            try {
                await action(cancellable);
            } finally {
                operation.finish(token);
            }
        },
        showToast: host.showToast,
        snapshotFor: () => 'snapshot',
    });
}
