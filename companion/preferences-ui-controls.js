import Adw from 'gi://Adw';
import { readView } from './client.js';
import { sourceSummary, sourceTechnicalDetails, sourceTitle, } from './client-views.js';
import { errorMessage } from './preferences-presentation.js';
import { createPreferencesRefreshView, reconcilePreferencesRefresh, } from './preferences-refresh.js';
export function createPreferencesUIControlPorts(root) {
    return {
        add: root.addView,
        applying: root.applying,
        busy: root.busy,
        cancellable: root.cancellable,
        details: root.sourceDetailsView,
        installReview: root.installReview,
        operationKind: root.operationKind,
        overview: root.overviewView,
        get selectedSource() {
            return root.selectedSource;
        },
        setSelectedSource: (source) => {
            root.selectedSource = source;
        },
        sourceFlow: root.sourceFlow,
        sourceList: root.sourceList,
        window: root.window,
    };
}
export function openAddReview(ports, activeSubpage, applying, clearReview) {
    if (activeSubpage !== null || applying) {
        return;
    }
    ports.sourceFlow.resetResult();
    ports.overview.status.set_label('');
    ports.overview.status.set_visible(false);
    clearReview('');
    // oxlint-disable-next-line typescript/no-deprecated -- preserve GNOME 51 native subpage navigation.
    ports.window.push_subpage(ports.add.navigationPage);
}
export function handlePreferencesUrlChanged(sourceFlow, sourceReview, invalidateReview, syncPreviewButton) {
    if (sourceReview !== null) {
        sourceFlow.clear('Repository URL changed. Choose the source action again to review it.');
    }
    invalidateReview();
    syncPreviewButton();
}
export function showInstallLinkRefusal(ports, activeSubpage, message) {
    let target = ports.overview.status;
    if (activeSubpage === ports.add.navigationPage) {
        target = ports.add.reviewStatus;
    }
    else if (activeSubpage === ports.details.navigationPage) {
        target = ports.details.sourceReviewStatus;
    }
    target.set_label(message);
    target.set_visible(true);
}
export function openInstallReview(ports, activeSubpage, repositoryUrl, isValid, clearReview) {
    if (!isValid(repositoryUrl)) {
        showInstallLinkRefusal(ports, activeSubpage, 'This link does not name a canonical GitHub repository. No source was added.');
        return false;
    }
    if (activeSubpage !== null ||
        ports.applying ||
        ports.installReview.reviewed !== null ||
        ports.sourceFlow.reviewed !== null) {
        showInstallLinkRefusal(ports, activeSubpage, 'Another Extstream review is active. Finish or close it before opening this link.');
        return false;
    }
    ports.sourceFlow.resetResult();
    ports.overview.status.set_label('');
    ports.overview.status.set_visible(false);
    clearReview('');
    ports.add.url.set_text(repositoryUrl);
    // oxlint-disable-next-line typescript/no-deprecated -- preserve GNOME 51 native subpage navigation.
    ports.window.push_subpage(ports.add.navigationPage);
    return true;
}
export function showPreferencesToast(
// oxlint-disable-next-line typescript/no-deprecated -- toast ownership stays with GNOME 51 prefs.
window, getCurrent, setCurrent, title) {
    const toast = new Adw.Toast({ title });
    setCurrent(toast);
    toast.connect('dismissed', () => {
        if (getCurrent() === toast) {
            setCurrent(null);
        }
    });
    // oxlint-disable-next-line typescript/no-deprecated -- preserve the GNOME 51 toast host.
    window.add_toast(toast);
}
// oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 provides native subpage navigation.
export function popPreferencesSubpage(window, applying) {
    if (applying) {
        return false;
    }
    // oxlint-disable-next-line typescript/no-deprecated -- preserve GNOME 51 native subpage navigation.
    window.pop_subpage();
    return true;
}
export function setPreferencesBusy(ports, busy) {
    const { add, details, installReview, overview, sourceFlow } = ports;
    for (const widget of [
        overview.retry,
        overview.addButton,
        add.url,
        add.notifyChoice,
        add.autoChoice,
    ]) {
        widget.set_sensitive(!busy);
    }
    installReview.syncControls();
    const cancellableRead = busy && !ports.applying;
    overview.cancelButton.set_sensitive(cancellableRead && ports.operationKind === 'refresh');
    overview.cancelButton.set_visible(cancellableRead && ports.operationKind === 'refresh');
    add.addCancelButton.set_sensitive(cancellableRead && ports.operationKind === 'preview');
    add.addCancelButton.set_visible(cancellableRead && ports.operationKind === 'preview');
    details.sourcePreviewCancel.set_sensitive(cancellableRead && ports.operationKind === 'source-preview');
    details.sourcePreviewCancel.set_visible(cancellableRead && ports.operationKind === 'source-preview');
    sourceFlow.syncControls();
}
export function cancelPreferencesRead(ports, message) {
    if (!ports.busy || ports.applying) {
        return;
    }
    ports.cancellable?.cancel();
    if (ports.operationKind === 'refresh') {
        ports.overview.status.set_label('Refresh cancelled. Existing source rows are unchanged.');
        ports.overview.status.set_visible(true);
    }
    else if (ports.operationKind === 'preview') {
        ports.add.reviewLabel.set_label(message);
        ports.add.reviewLabel.set_visible(true);
        ports.add.reviewStatus.set_label('');
        ports.add.reviewStatus.set_visible(false);
    }
    else if (ports.operationKind === 'source-preview') {
        ports.details.sourceReviewLabel.set_label('');
        ports.details.sourceReviewStatus.set_label(message);
        ports.details.sourceReviewStatus.set_visible(true);
        ports.details.sourceTechnical.set_visible(false);
    }
}
export function openSourceDetails(ports, activeSubpage, row) {
    if (activeSubpage === ports.details.navigationPage && ports.selectedSource?.uuid === row.uuid) {
        return;
    }
    if (activeSubpage === ports.add.navigationPage || activeSubpage !== null) {
        return;
    }
    ports.setSelectedSource(row);
    ports.sourceFlow.prepareSelection();
    ports.overview.status.set_label('');
    ports.overview.status.set_visible(false);
    ports.details.technicalExpander.set_expanded(false);
    ports.details.navigationPage.set_title(sourceTitle(row));
    ports.details.detailSummary.set_title(sourceTitle(row));
    ports.details.detailText.set_label(sourceSummary(row));
    ports.details.technicalText.set_label(sourceTechnicalDetails(row));
    ports.sourceFlow.syncControls();
    // oxlint-disable-next-line typescript/no-deprecated -- preserve GNOME 51 native subpage navigation.
    ports.window.push_subpage(ports.details.navigationPage);
}
export function leavePreferencesSubpage(ports, page, review, sourceReview, clearReview) {
    if (ports.applying) {
        return;
    }
    if (page === ports.add.navigationPage &&
        (review !== null || ports.operationKind === 'preview')) {
        if (ports.operationKind === 'preview') {
            ports.cancellable?.cancel();
        }
        clearReview('Review closed. No source was added.');
    }
    if (page === ports.details.navigationPage) {
        if (ports.operationKind === 'source-preview') {
            ports.cancellable?.cancel();
        }
        if (sourceReview !== null || ports.operationKind === 'source-preview') {
            ports.sourceFlow.clear('Source review closed. No source action was applied.');
        }
        ports.setSelectedSource(null);
    }
}
export async function refreshPreferencesSources(ports, executable, cancellable, isCurrentOwner, createRow) {
    try {
        const rows = await readView(executable, 'sources', cancellable);
        if (!isCurrentOwner() || cancellable.is_cancelled()) {
            return;
        }
        const view = createPreferencesRefreshView(ports.overview, ports.details, {
            add: (row) => {
                ports.overview.group.add(row);
            },
            create: createRow,
            remove: (row) => {
                ports.overview.group.remove(row);
            },
        });
        reconcilePreferencesRefresh(rows, view, {
            captureFocusMatcher: () => {
                const focus = ports.window.get_focus();
                return (row) => row === focus || focus?.is_ancestor(row) === true;
            },
            getSelectedSource: () => ports.selectedSource,
            setSelectedSource: ports.setSelectedSource,
        }, { sourceFlow: ports.sourceFlow, sourceList: ports.sourceList });
    }
    catch (error) {
        if (isCurrentOwner() && !cancellable.is_cancelled()) {
            ports.overview.status.set_label(`Could not refresh tracked sources. ${errorMessage(error)}`);
            ports.overview.status.set_visible(true);
        }
    }
}
