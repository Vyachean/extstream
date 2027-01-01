function errorMessage(error) {
    return typeof error === 'object' && error !== null && 'message' in error
        ? error.message
        : error;
}
function selectedMode(view) {
    if (view.autoChoice.get_active()) {
        return 'auto';
    }
    if (view.notifyChoice.get_active()) {
        return 'notify';
    }
    return null;
}
function setMode(view, mode) {
    view.notifyChoice.set_active(mode === 'notify');
    view.autoChoice.set_active(mode === 'auto');
}
function syncApplySensitive(view, callbacks, state) {
    view.applyButton.set_visible(state.reviewed !== null);
    view.applyButton.set_sensitive(!callbacks.isBusy() && state.reviewed !== null && selectedMode(view) !== null);
    view.previewButton.set_visible(state.reviewed === null);
    view.cancelReviewButton.set_visible(state.reviewed !== null);
    view.cancelReviewButton.set_sensitive(!callbacks.isBusy() && state.reviewed !== null);
}
function clearReview(view, callbacks, state, message) {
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
function showPreview(view, callbacks, state, previewResult) {
    state.reviewed = previewResult;
    const scope = previewResult.registered_only
        ? `Registered source; current mode: ${previewResult.existing_mode}.`
        : 'New source.';
    view.reviewLabel.set_label(`${previewResult.display_name} · ${previewResult.release_tag}. ${scope}`);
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
function showPreviewError(view, callbacks, state, error) {
    state.reviewed = null;
    setMode(view, null);
    syncApplySensitive(view, callbacks, state);
    view.reviewLabel.set_label('');
    view.reviewLabel.set_visible(false);
    view.reviewStatus.set_label(`${callbacks.plain(errorMessage(error))} For managed, unmanaged, or ambiguous local extensions, use extstream install for the guided ownership decision.`);
    view.reviewStatus.set_visible(true);
}
async function previewInstall(view, callbacks, state) {
    let canonical;
    try {
        canonical = callbacks.normalizeUrl(view.url.get_text());
    }
    catch (error) {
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
            if (callbacks.isClosed() ||
                cancellable.is_cancelled() ||
                view.url.get_text() !== canonical) {
                return;
            }
            showPreview(view, callbacks, state, previewResult);
        }
        catch (error) {
            if (!callbacks.isClosed() && !cancellable.is_cancelled()) {
                showPreviewError(view, callbacks, state, error);
            }
        }
    });
}
async function applyInstall(view, callbacks, state) {
    const exactReview = state.reviewed;
    const mode = selectedMode(view);
    if (exactReview === null || mode === null) {
        view.reviewStatus.set_label('Choose Notify me or Apply automatically explicitly before confirming.');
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
            view.reviewStatus.set_label(`Added ${result.uuid} at ${result.installed_tag} with ${result.mode} mode.`);
            syncApplySensitive(view, callbacks, state);
            callbacks.onAdded(result);
        }
        catch (error) {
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
function syncPreviewButton(view, callbacks) {
    let valid = false;
    try {
        valid = callbacks.isValidRepositoryUrl(callbacks.normalizeUrl(view.url.get_text()));
    }
    catch {
        valid = false;
    }
    view.previewButton.set_sensitive(!callbacks.isBusy() && valid);
    const invalid = view.url.get_text().trim().length > 0 && !valid;
    view.urlMessage.set_label('Enter a GitHub repository URL such as https://github.com/owner/repository.');
    view.urlMessage.set_visible(invalid);
}
export function createInstallReviewFlow(view, callbacks) {
    const controls = view;
    const state = { reviewed: null };
    function clear(message) {
        clearReview(controls, callbacks, state, message);
    }
    function preview() {
        return previewInstall(controls, callbacks, state);
    }
    function apply() {
        return applyInstall(controls, callbacks, state);
    }
    const syncPreview = () => {
        syncPreviewButton(controls, callbacks);
    };
    const syncApply = () => {
        syncApplySensitive(controls, callbacks, state);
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
        setBusy: () => {
            syncPreview();
            syncApply();
        },
        syncApplySensitive: syncApply,
        syncPreviewButton: syncPreview,
    };
}
