import type {
    SourceAction,
    SourceActionPreview,
    SourceActionResult,
} from '../companion/client-review.js';
import type { SourceRow } from '../companion/client-views.js';
import { PreferencesOperation } from '../companion/preferences-operation.js';
import {
    createSourceActionFlow,
    type CancellablePort,
    type SourceActionFlow,
    type SourceFlowCallbacks,
} from '../companion/preferences-source-flow.js';
import type { SourceFlowView } from '../companion/preferences-source-review.js';

export const UUID = 'example@example.test';
export const SNAPSHOT = 'snapshot-1';

export class Control {
    public classes = new Set<string>();
    public expanded = false;
    public label = '';
    public sensitive = false;
    public visible = false;
    public add_css_class(name: string): void {
        this.classes.add(name);
    }
    public remove_css_class(name: string): void {
        this.classes.delete(name);
    }
    public get_label(): string {
        return this.label;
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
    public set_visible(value: boolean): void {
        this.visible = value;
    }
}

export interface TestCancellable extends CancellablePort {
    cancelled: boolean;
}

export function testCancellable(): TestCancellable {
    const cancellable: TestCancellable = {
        cancel: () => {
            cancellable.cancelled = true;
        },
        cancelled: false,
        is_cancelled: () => cancellable.cancelled,
    };
    return cancellable;
}

export function deferred<V>(): {
    readonly promise: Promise<V>;
    readonly reject: (error: unknown) => void;
    readonly resolve: (value: V) => void;
} {
    const settled: { resolve?: (value: V) => void; reject?: (error: unknown) => void } = {};
    const promise = new Promise<V>((resolve, reject) => {
        settled.resolve = resolve;
        settled.reject = reject;
    });
    return {
        promise,
        reject: (error) => settled.reject?.(error),
        resolve: (value) => settled.resolve?.(value),
    };
}

export function flush(): Promise<void> {
    return new Promise((resolve) => {
        setTimeout(resolve, 0);
    });
}

export function row(mode: 'notify' | 'auto' = 'notify'): SourceRow {
    return {
        available_version: null,
        display_name: 'Example',
        installed_version: '1.0',
        mode,
        state: 'installed',
        url: 'https://github.com/owner/repository',
        uuid: UUID,
    };
}

export function preview(overrides: Partial<SourceActionPreview> = {}): SourceActionPreview {
    const base: SourceActionPreview = {
        action: 'auto',
        asset_id: 'asset-1',
        current_mode: 'notify',
        digest: 'a'.repeat(64),
        format: 'extstream-companion-source-action-preview',
        has_previous: false,
        owner_id: 'owner',
        pending: false,
        release_id: 'release-1',
        release_tag: 'v1',
        repository_id: 'repository',
        repository_url: 'https://github.com/owner/repository',
        restrictions: [],
        state_binding: 'b'.repeat(64),
        uuid: UUID,
        verified_baseline: true,
        version: 1,
        warning: '',
    };
    return Object.assign(base, overrides);
}

export function result(action: SourceAction): SourceActionResult {
    return { action, format: 'extstream-companion-source-action-result', uuid: UUID, version: 1 };
}

export interface Options {
    readonly applyResult?: (reviewed: SourceActionPreview) => Promise<SourceActionResult>;
    readonly latest?: SourceRow | null;
    readonly missing?: boolean;
    readonly previewResult?: (action: SourceAction) => Promise<SourceActionPreview>;
}

export interface Harness {
    readonly applied: SourceActionPreview[];
    readonly controls: Record<keyof SourceFlowView, Control>;
    readonly counts: { pops: number; refreshes: number };
    readonly flow: SourceActionFlow;
    readonly installClears: string[];
    readonly operation: PreferencesOperation<TestCancellable>;
    readonly previews: SourceAction[];
    readonly setLatest: (value: SourceRow | null) => void;
    readonly toasts: string[];
}

function controlSet(): Record<keyof SourceFlowView, Control> {
    return {
        detailAuto: new Control(),
        detailNotify: new Control(),
        detailRemove: new Control(),
        sourceCancel: new Control(),
        sourceConfirm: new Control(),
        sourceGroup: new Control(),
        sourceReviewLabel: new Control(),
        sourceReviewStatus: new Control(),
        sourceTechnical: new Control(),
        sourceTechnicalText: new Control(),
    };
}

// Mirrors the root controller: finishing an exclusive operation re-syncs the review controls.
function runnerFor(
    operation: PreferencesOperation<TestCancellable>,
    resync: () => void,
): SourceFlowCallbacks<TestCancellable>['runExclusive'] {
    return async (kind, action) => {
        const token = operation.begin(kind, testCancellable());
        if (token === null) {
            return;
        }
        try {
            await action(token.cancellable);
        } finally {
            operation.finish(token);
            if (!operation.isClosed) {
                resync();
            }
        }
    };
}

export function harness(options: Options = {}): Harness {
    const operation = new PreferencesOperation<TestCancellable>();
    const applied: SourceActionPreview[] = [];
    const previews: SourceAction[] = [];
    const installClears: string[] = [];
    const toasts: string[] = [];
    const counts = { pops: 0, refreshes: 0 };
    let latest: SourceRow | null = options.latest === undefined ? row() : options.latest;
    const controls = controlSet();
    const holder: { flow?: SourceActionFlow } = {};
    const applyResult =
        options.applyResult ??
        ((value: SourceActionPreview): Promise<SourceActionResult> =>
            Promise.resolve(result(value.action)));
    const previewResult =
        options.previewResult ??
        ((action: SourceAction): Promise<SourceActionPreview> =>
            Promise.resolve(preview({ action })));
    const callbacks: SourceFlowCallbacks<TestCancellable> = {
        applyAction: (reviewed) => {
            applied.push(reviewed);
            return applyResult(reviewed);
        },
        clearInstallReview: (message) => {
            installClears.push(message);
        },
        isBusy: () => operation.busy,
        isClosed: () => operation.isClosed,
        latestListRow: () => latest,
        operationKind: () => operation.kind,
        previewAction: (_uuid, action) => {
            previews.push(action);
            return previewResult(action);
        },
        requestPop: () => {
            counts.pops += 1;
        },
        requestRefresh: () => {
            counts.refreshes += 1;
        },
        resultTitle: (uuid) => `title:${uuid}`,
        runExclusive: runnerFor(operation, () => holder.flow?.syncControls()),
        showToast: (title) => {
            toasts.push(title);
        },
        snapshotFor: () => (options.missing === true ? undefined : SNAPSHOT),
    };
    const flow = createSourceActionFlow(controls, callbacks);
    holder.flow = flow;
    return {
        applied,
        controls,
        counts,
        flow,
        installClears,
        operation,
        previews,
        setLatest: (value) => {
            latest = value;
        },
        toasts,
    };
}
