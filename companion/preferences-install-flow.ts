import type { InstallPreview, InstallResult, UpdateMode } from './client-review.js';
import type { CancellablePort as OperationCancellablePort } from './preferences-operation.js';
export interface CancellablePort extends OperationCancellablePort {
    readonly is_cancelled: () => boolean;
}
interface VisibilityPort {
    readonly set_visible: (visible: boolean) => void;
}
interface LabelPort extends VisibilityPort {
    readonly set_label: (label: string) => void;
}
interface ActionPort extends LabelPort {
    readonly set_sensitive: (sensitive: boolean) => void;
}
interface TogglePort {
    readonly get_active: () => boolean;
    readonly set_active: (active: boolean) => void;
}
interface ReviewExpanderPort extends VisibilityPort {
    readonly set_expanded: (expanded: boolean) => void;
}
export interface InstallReviewView {
    readonly applyButton: ActionPort;
    readonly autoChoice: TogglePort;
    readonly autoRow: VisibilityPort;
    readonly cancelReviewButton: ActionPort;
    readonly notifyChoice: TogglePort;
    readonly notifyRow: VisibilityPort;
    readonly previewButton: ActionPort;
    readonly reviewLabel: LabelPort;
    readonly reviewStatus: LabelPort;
    readonly reviewTechnical: ReviewExpanderPort;
    readonly reviewTechnicalText: LabelPort;
    readonly url: { readonly get_text: () => string; readonly set_text: (text: string) => void };
    readonly urlMessage: LabelPort;
}
export interface InstallReviewCallbacks<T extends CancellablePort> {
    readonly applyInstall: (
        preview: InstallPreview,
        mode: UpdateMode,
        cancellable: T,
    ) => Promise<InstallResult>;
    readonly clearSourceReview: (message: string) => void;
    readonly isClosed: () => boolean;
    readonly isBusy: () => boolean;
    readonly isValidRepositoryUrl: (url: string) => boolean;
    readonly normalizeUrl: (url: string) => string;
    readonly onAdded: (result: InstallResult) => void;
    readonly onApplyError: (error: unknown) => void;
    readonly onPreview: (url: string, cancellable: T) => Promise<InstallPreview>;
    readonly plain: (value: unknown) => string;
    readonly runExclusive: (
        kind: 'preview' | 'apply',
        action: (cancellable: T) => Promise<void>,
    ) => Promise<void>;
    readonly reviewDetails: (preview: InstallPreview) => string;
}
export interface InstallReviewFlow<T extends CancellablePort> {
    readonly reviewed: InstallPreview | null;
    readonly clear: (message: string) => void;
    readonly invalidate: () => void;
    readonly preview: () => Promise<void>;
    readonly apply: () => Promise<void>;
    readonly syncApplySensitive: () => void;
    readonly syncPreviewButton: () => void;
    readonly syncControls: () => void;
}
interface ReviewState {
    reviewed: InstallPreview | null;
}
function errorMessage(error: unknown): unknown {
    return typeof error === 'object' && error !== null && 'message' in error
        ? error.message
        : error;
}
function selectedMode(view: InstallReviewView): UpdateMode | null {
    if (view.autoChoice.get_active()) {
        return 'auto';
    }
    if (view.notifyChoice.get_active()) {
        return 'notify';
    }
    return null;
}
function setMode(view: InstallReviewView, mode: UpdateMode | null): void {
    view.notifyChoice.set_active(mode === 'notify');
    view.autoChoice.set_active(mode === 'auto');
}
function syncApplySensitive<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
    state: ReviewState,
): void {
    view.applyButton.set_visible(state.reviewed !== null);
    view.applyButton.set_sensitive(
        !callbacks.isBusy() && state.reviewed !== null && selectedMode(view) !== null,
    );
    view.previewButton.set_visible(state.reviewed === null);
    view.cancelReviewButton.set_visible(state.reviewed !== null);
    view.cancelReviewButton.set_sensitive(!callbacks.isBusy() && state.reviewed !== null);
}
function clearReview<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
    state: ReviewState,
    message: string,
): void {
    state.reviewed = null;
    setMode(view, null);
    view.reviewLabel.set_label('');
    view.reviewLabel.set_visible(false);
    view.reviewTechnicalText.set_label('');
    view.reviewTechnical.set_expanded(false);
    view.reviewStatus.set_label(message);
    view.reviewStatus.set_visible(Boolean(message));
    view.reviewTechnical.set_visible(false);
    view.notifyRow.set_visible(false);
    view.autoRow.set_visible(false);
    syncApplySensitive(view, callbacks, state);
}
function showPreview<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
    state: ReviewState,
    previewResult: InstallPreview,
): void {
    state.reviewed = previewResult;
    const scope = previewResult.registered_only
        ? `Registered source; current mode: ${previewResult.existing_mode}.`
        : 'New source.';
    view.reviewLabel.set_label(
        `${previewResult.display_name} · ${previewResult.release_tag}. ${scope}`,
    );
    view.reviewLabel.set_visible(true);
    view.reviewTechnicalText.set_label(callbacks.reviewDetails(previewResult));
    view.reviewTechnical.set_expanded(false);
    view.reviewTechnical.set_visible(true);
    view.notifyRow.set_visible(true);
    view.autoRow.set_visible(true);
    view.reviewStatus.set_label('');
    view.reviewStatus.set_visible(false);
    syncApplySensitive(view, callbacks, state);
    view.cancelReviewButton.set_sensitive(true);
}
function showPreviewError<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
    state: ReviewState,
    error: unknown,
): void {
    state.reviewed = null;
    setMode(view, null);
    syncApplySensitive(view, callbacks, state);
    view.reviewLabel.set_label('');
    view.reviewLabel.set_visible(false);
    view.reviewStatus.set_label(
        `${callbacks.plain(errorMessage(error))} For managed, unmanaged, or ambiguous local extensions, use extstream install for the guided ownership decision.`,
    );
    view.reviewStatus.set_visible(true);
}
async function previewInstall<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
    state: ReviewState,
): Promise<void> {
    let canonical: string;
    try {
        canonical = callbacks.normalizeUrl(view.url.get_text());
    } catch (error) {
        state.reviewed = null;
        setMode(view, null);
        syncApplySensitive(view, callbacks, state);
        view.reviewLabel.set_visible(false);
        view.reviewStatus.set_label(callbacks.plain(errorMessage(error)));
        view.reviewStatus.set_visible(true);
        return;
    }
    view.url.set_text(canonical);
    await callbacks.runExclusive('preview', async (cancellable) => {
        callbacks.clearSourceReview('');
        state.reviewed = null;
        syncApplySensitive(view, callbacks, state);
        setMode(view, null);
        view.reviewLabel.set_label('');
        view.reviewLabel.set_visible(false);
        view.reviewTechnical.set_visible(false);
        view.notifyRow.set_visible(false);
        view.autoRow.set_visible(false);
        view.reviewStatus.set_label('Checking repository and release…');
        view.reviewStatus.set_visible(true);
        try {
            const previewResult = await callbacks.onPreview(canonical, cancellable);
            if (
                callbacks.isClosed() ||
                cancellable.is_cancelled() ||
                view.url.get_text() !== canonical
            ) {
                return;
            }
            showPreview(view, callbacks, state, previewResult);
        } catch (error) {
            if (!callbacks.isClosed() && !cancellable.is_cancelled()) {
                showPreviewError(view, callbacks, state, error);
            }
        }
    });
}
async function applyInstall<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
    state: ReviewState,
): Promise<void> {
    const exactReview = state.reviewed;
    const mode = selectedMode(view);
    if (exactReview === null || mode === null) {
        view.reviewStatus.set_label(
            'Choose Notify me or Apply automatically explicitly before confirming.',
        );
        return;
    }
    await callbacks.runExclusive('apply', async (cancellable) => {
        try {
            const result = await callbacks.applyInstall(exactReview, mode, cancellable);
            if (callbacks.isClosed()) {
                return;
            }
            state.reviewed = null;
            setMode(view, null);
            view.reviewLabel.set_label('');
            view.reviewLabel.set_visible(false);
            view.reviewStatus.set_label(
                `Added ${result.uuid} at ${result.installed_tag} with ${result.mode} mode.`,
            );
            syncApplySensitive(view, callbacks, state);
            callbacks.onAdded(result);
        } catch (error) {
            state.reviewed = null;
            setMode(view, null);
            view.reviewLabel.set_label('');
            view.reviewLabel.set_visible(false);
            syncApplySensitive(view, callbacks, state);
            if (!callbacks.isClosed()) {
                callbacks.onApplyError(error);
            }
        }
    });
}
function syncPreviewButton<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
): void {
    let valid = false;
    try {
        valid = callbacks.isValidRepositoryUrl(callbacks.normalizeUrl(view.url.get_text()));
    } catch {
        valid = false;
    }
    view.previewButton.set_sensitive(!callbacks.isBusy() && valid);
    const invalid = view.url.get_text().trim().length > 0 && !valid;
    view.urlMessage.set_label(
        'Enter a GitHub repository URL such as https://github.com/owner/repository.',
    );
    view.urlMessage.set_visible(invalid);
}
export function createInstallReviewFlow<T extends CancellablePort>(
    view: InstallReviewView,
    callbacks: InstallReviewCallbacks<T>,
): InstallReviewFlow<T> {
    const state: ReviewState = { reviewed: null };
    function clear(message: string): void {
        clearReview(view, callbacks, state, message);
    }
    function preview(): Promise<void> {
        return previewInstall(view, callbacks, state);
    }
    function apply(): Promise<void> {
        return applyInstall(view, callbacks, state);
    }
    const syncPreview = (): void => {
        syncPreviewButton(view, callbacks);
    };
    const syncApply = (): void => {
        syncApplySensitive(view, callbacks, state);
    };
    return {
        apply,
        clear,
        invalidate: () => {
            clear('');
        },
        preview,
        get reviewed() {
            return state.reviewed;
        },
        syncControls: () => {
            syncPreview();
            syncApply();
        },
        syncApplySensitive: syncApply,
        syncPreviewButton: syncPreview,
    };
}
