import assert from 'node:assert/strict';
import test from 'node:test';
import type { InstallPreview, InstallResult, UpdateMode } from '../companion/client-review.js';
import {
    createInstallReviewFlow,
    type CancellablePort,
    type InstallReviewCallbacks,
    type InstallReviewView,
} from '../companion/preferences-install-flow.js';

class Control {
    public active = false;
    public expanded = false;
    public label = '';
    public sensitive = false;
    public visible = false;
    public set_label(value: string): void {
        this.label = value;
    }
    public set_visible(value: boolean): void {
        this.visible = value;
    }
    public set_sensitive(value: boolean): void {
        this.sensitive = value;
    }
    public set_expanded(value: boolean): void {
        this.expanded = value;
    }
    public get_active(): boolean {
        return this.active;
    }
    public set_active(value: boolean): void {
        this.active = value;
    }
}

interface ViewFixture {
    readonly applyButton: Control;
    readonly view: InstallReviewView;
}

function makeView(): ViewFixture {
    let url = 'https://github.com/owner/repository';
    const applyButton = new Control();
    return {
        applyButton,
        view: {
            applyButton,
            autoChoice: new Control(),
            autoRow: new Control(),
            cancelReviewButton: new Control(),
            notifyChoice: new Control(),
            notifyRow: new Control(),
            previewButton: new Control(),
            reviewLabel: new Control(),
            reviewStatus: new Control(),
            reviewTechnical: new Control(),
            reviewTechnicalText: new Control(),
            url: {
                get_text: () => url,
                set_text: (value) => {
                    url = value;
                },
            },
            urlMessage: new Control(),
        },
    };
}

function makePreview(): InstallPreview {
    return {
        asset_id: 'asset-1',
        asset_name: 'extension.zip',
        available_modes: ['notify', 'auto'],
        digest: 'a'.repeat(64),
        display_name: 'Example extension',
        existing_mode: null,
        format: 'extstream-companion-install-preview',
        gnome_major: 51,
        owner_id: 'owner',
        registered_only: false,
        release_id: 'release-1',
        release_tag: 'v1',
        repository_id: 'owner/repository',
        repository_url: 'https://github.com/owner/repository',
        uuid: 'example@example.test',
        version: 1,
    };
}

interface FlowOptions {
    readonly apply?: (preview: InstallPreview, mode: UpdateMode) => Promise<InstallResult>;
    readonly isClosed?: () => boolean;
    readonly preview?: (url: string, cancellable: CancellablePort) => Promise<InstallPreview>;
}

interface FlowFixture {
    readonly applyCalls: { readonly mode: UpdateMode; readonly preview: InstallPreview }[];
    readonly flow: ReturnType<typeof createInstallReviewFlow>;
}

function noOp(): void {
    assert.ok(true);
}

function makeFlow(view: InstallReviewView, options: FlowOptions): FlowFixture {
    const applyCalls: { mode: UpdateMode; preview: InstallPreview }[] = [];
    const callbacks: InstallReviewCallbacks = {
        applyInstall: (preview, mode) => {
            applyCalls.push({ mode, preview });
            return (
                options.apply?.(preview, mode) ??
                Promise.resolve({
                    format: 'extstream-companion-install-result',
                    installed_tag: 'v1',
                    mode,
                    uuid: preview.uuid,
                    version: 1,
                })
            );
        },
        clearSourceReview: noOp,
        isBusy: () => false,
        isClosed: options.isClosed ?? (() => false),
        isValidRepositoryUrl: () => true,
        normalizeUrl: (value) => value,
        onAdded: noOp,
        onApplyError: noOp,
        onPreview: options.preview ?? (() => Promise.resolve(makePreview())),
        plain: String,
        reviewDetails: () => 'details',
        runExclusive: (_kind, action) =>
            action({
                cancel: noOp,
                is_cancelled: () => false,
            }),
    };
    return { applyCalls, flow: createInstallReviewFlow(view, callbacks) };
}

await test('apply preserves the exact reviewed object and explicit selected mode', async () => {
    const { applyButton, view } = makeView();
    const preview = makePreview();
    const { applyCalls, flow } = makeFlow(view, { preview: () => Promise.resolve(preview) });

    await flow.preview();
    assert.equal(flow.reviewed, preview);
    view.autoChoice.set_active(true);
    flow.syncApplySensitive();
    assert.equal(applyButton.sensitive, true);
    await flow.apply();

    const [applied] = applyCalls;
    assert.ok(applied);
    assert.equal(applied.preview, preview);
    assert.equal(applied.mode, 'auto');
    assert.equal(flow.reviewed, null);
});

await test('the notify mode remains a distinct explicit choice', async () => {
    const { view } = makeView();
    const { applyCalls, flow } = makeFlow(view, {});

    await flow.preview();
    view.notifyChoice.set_active(true);
    await flow.apply();

    const [applied] = applyCalls;
    assert.ok(applied);
    assert.equal(applied.mode, 'notify');
});

await test('preview completion for a stale URL cannot create a review', async () => {
    const { applyButton, view } = makeView();
    let finishPreview!: (preview: InstallPreview) => void;
    const { flow } = makeFlow(view, {
        preview: () =>
            new Promise((resolve) => {
                finishPreview = resolve;
            }),
    });

    const pending = flow.preview();
    view.url.set_text('https://github.com/owner/changed');
    finishPreview(makePreview());
    await pending;
    assert.equal(flow.reviewed, null);
    assert.equal(applyButton.visible, false);
});
