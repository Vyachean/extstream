import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {executablePath} from './config.js';
import {applyInstall, applySourceAction, isValidRepositoryUrl, previewInstall, previewSourceAction, readView, sourceSummary, sourceTechnicalDetails, sourceTitle} from './client.js';
import {installPreviewDetails, normalizeUrl, plain, sourceSnapshot} from './preferences-presentation.js';
import {createAddReviewView} from './preferences-add-view.js';
import {createOverviewView, createSourceRow as createOverviewSourceRow} from './preferences-overview.js';
import {createSourceDetailsView} from './preferences-source-view.js';
import {PreferencesOperation} from './preferences-operation.js';
import {createInstallReviewFlow} from './preferences-install-flow.js';
import {createSourceActionFlow} from './preferences-source-flow.js';
import {createSourceListRow, SourceListState} from './preferences-source-list.js';

export default class ExtstreamPreferencesUI {
    openInstallReview(repositoryUrl) {
        if (!isValidRepositoryUrl(repositoryUrl)) {
            this.showInstallLinkRefusal('This link does not name a canonical GitHub repository. No source was added.');
            return false;
        }
        if (this._activeSubpage !== null || this._applying || this._review !== null || this._sourceReview !== null) {
            this.showInstallLinkRefusal('Another Extstream review is active. Finish or close it before opening this link.');
            return false;
        }
        this._sourceFlow.resetResult();
        this._status.set_label('');
        this._status.set_visible(false);
        this._clearReview('');
        this._url.set_text(repositoryUrl);
        this._window.push_subpage(this._addNavigationPage);
        return true;
    }

    showInstallLinkRefusal(message) {
        const target = this._activeSubpage === this._addNavigationPage ? this._reviewStatus
            : this._activeSubpage === this._detailPage ? this._sourceReviewStatus : this._status;
        target.set_label(message);
        target.set_visible(true);
    }

    fillPreferencesWindow(window) {
        window.set_title('Extstream');
        window.set_default_size(620, 680);
        this._window = window;
        this._operation = new PreferencesOperation();
        this._selectedSource = null;
        this._sourceList = new SourceListState();
        this._refreshIdle = 0;
        this._activeSubpage = null;
        this._shownSubpage = null;
        this._activeToast = null;

        const overview = createOverviewView({
            onRefresh: () => this._refresh(),
            onAdd: () => {
                if (this._activeSubpage === null && !this._applying) {
                    this._sourceFlow.resetResult();
                    this._status.set_label('');
                    this._status.set_visible(false);
                    this._clearReview('');
                    this._window.push_subpage(this._addNavigationPage);
                }
            },
            onCancel: () => {
                this._cancellable?.cancel();
                if (this._operationKind === 'preview') this._reviewLabel.set_label('Preview cancelled. No source was added.');
                else if (this._operationKind === 'source-preview') this._sourceReviewLabel.set_label('Source preview cancelled. No source action was applied.');
                else if (this._operationKind === 'refresh') {
                    this._status.set_label('Refresh cancelled. Existing source rows are unchanged.');
                    this._status.set_visible(true);
                }
            },
            onOpen: row => this._openSource(this._sourceRowsByUuid.get(row.uuid) ?? row),
        });
        this._page = overview.page;
        this._group = overview.group;
        this._status = overview.status;
        this._retry = overview.retry;
        this._addButton = overview.addButton;
        this._emptyGuidance = overview.emptyGuidance;
        this._cancelButton = overview.cancelButton;

        const add = createAddReviewView({
            onUrlChanged: () => {
                // A changed add target must not leave a source review on screen that no longer matches the add flow.
                if (this._sourceReview !== null) this._sourceFlow.clear('Repository URL changed. Choose the source action again to review it.');
                this._invalidateReview();
                this._syncPreviewButton();
            },
            onPreview: () => this._previewInstall(),
            onCancelPreview: () => this._cancelRead('Preview cancelled. No source was added.'),
            onChoiceChanged: () => this._syncApplySensitive(),
            onApply: () => this._applyInstall(),
            onCancelReview: () => this._clearReview('Review cancelled. No source was added.'),
        });
        this._addGroup = add.group;
        this._url = add.url;
        this._urlMessage = add.urlMessage;
        this._previewButton = add.previewButton;
        this._addCancelButton = add.addCancelButton;
        this._reviewLabel = add.reviewLabel;
        this._reviewTechnical = add.reviewTechnical;
        this._reviewTechnicalText = add.reviewTechnicalText;
        this._notifyChoice = add.notifyChoice;
        this._autoChoice = add.autoChoice;
        this._notifyRow = add.notifyRow;
        this._autoRow = add.autoRow;
        this._applyButton = add.applyButton;
        this._cancelReviewButton = add.cancelReviewButton;
        this._reviewStatus = add.reviewStatus;
        this._installReview = createInstallReviewFlow(add, {
            applyInstall: (reviewed, mode, cancellable) => applyInstall(executablePath, reviewed, mode, cancellable),
            clearSourceReview: message => this._sourceFlow.clear(message),
            isClosed: () => this._closed,
            isBusy: () => this._busy,
            isValidRepositoryUrl,
            normalizeUrl,
            onAdded: () => {
                this._operation.requestPop();
                this._showToast('Extension added');
                this._operation.requestRefresh();
            },
            onApplyError: error => {
                this._reviewStatus.set_label(`Could not confirm installation. Do not retry automatically. ${plain(error?.message ?? error)} Inspect with extstream list and extstream doctor.`);
                this._operation.requestRefresh();
            },
            onPreview: (url, cancellable) => previewInstall(executablePath, url, cancellable),
            plain,
            runExclusive: (kind, action) => this._exclusive(kind, action),
            reviewDetails: installPreviewDetails,
        });
        this._addContentPage = add.page;
        this._addToolbarView = add.toolbarView;
        this._addHeaderBar = add.headerBar;
        this._addNavigationPage = add.navigationPage;
        this._installReview.syncPreviewButton();

        const details = createSourceDetailsView({
            onAction: action => this._sourceFlow.begin(this._selectedSource, action),
            onConfirm: () => this._sourceFlow.apply(),
            onCancel: () => this._sourceFlow.clear('Source review cancelled. No source action was applied.'),
            onCancelPreview: () => this._cancelRead('Source action preview cancelled. No action was applied.'),
        });
        this._detailContentPage = details.detailPage;
        this._detailSummary = details.detailSummary;
        this._detailText = details.detailText;
        this._technicalExpander = details.technicalExpander;
        this._technicalText = details.technicalText;
        this._technicalRow = details.technicalRow;
        this._detailActions = details.detailActions;
        this._detailNotify = details.detailNotify;
        this._detailAuto = details.detailAuto;
        this._detailRemove = details.detailRemove;
        this._detailRemoveRow = details.detailRemoveRow;
        this._detailNotifyRow = details.detailNotifyRow;
        this._detailAutoRow = details.detailAutoRow;
        this._detailDanger = details.detailDanger;
        this._sourceGroup = details.sourceGroup;
        this._sourceReviewLabel = details.sourceReviewLabel;
        this._sourceReviewStatus = details.sourceReviewStatus;
        this._sourceTechnical = details.sourceTechnical;
        this._sourceTechnicalText = details.sourceTechnicalText;
        this._sourceConfirm = details.sourceConfirm;
        this._sourceCancel = details.sourceCancel;
        this._sourcePreviewCancel = details.sourcePreviewCancel;
        this._detailToolbarView = details.toolbarView;
        this._detailHeaderBar = details.headerBar;
        this._detailPage = details.navigationPage;
        this._sourceFlow = createSourceActionFlow(details, {
            applyAction: (reviewed, cancellable) => applySourceAction(executablePath, reviewed, cancellable),
            clearInstallReview: message => this._clearReview(message),
            isBusy: () => this._busy,
            isClosed: () => this._closed,
            latestListRow: () => this._selectedListRow(),
            operationKind: () => this._operationKind,
            previewAction: (uuid, action, cancellable) => previewSourceAction(executablePath, uuid, action, cancellable),
            requestPop: () => this._operation.requestPop(),
            requestRefresh: () => this._operation.requestRefresh(),
            resultTitle: uuid => this._sourceTitleFor(uuid),
            runExclusive: (kind, action) => this._exclusive(kind, action),
            showToast: title => this._showToast(title),
            snapshotFor: uuid => this._snapshots.get(uuid),
        });
        this._window.add(this._page);
        for (const page of [this._addNavigationPage, this._detailPage]) {
            page.connect('showing', () => { this._activeSubpage = page; });
            page.connect('shown', () => { this._shownSubpage = page; });
            page.connect('hiding', () => {
                if (this._activeSubpage === page) this._activeSubpage = null;
                this._leaveSubpage(page);
            });
            page.connect('hidden', () => {
                if (this._shownSubpage === page) this._shownSubpage = null;
            });
        }

        this._refresh();
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 30, () => {
            this._refresh();
            return this._closed ? GLib.SOURCE_REMOVE : GLib.SOURCE_CONTINUE;
        });
        window.connect('close-request', () => this._handleCloseRequest());
    }

    _handleCloseRequest() {
        if (this._operation.close() === 'refused') {
            this._status.set_label('An operation is still running. Wait for its result before closing this window.');
            return true;
        }
        if (this._timer) GLib.Source.remove(this._timer);
        this._timer = 0;
        if (this._refreshIdle) GLib.Source.remove(this._refreshIdle);
        this._refreshIdle = 0;
        this._sourceFlow.dropReview();
        return false;
    }

    _showToast(title) {
        const toast = new Adw.Toast({title});
        this._activeToast = toast;
        toast.connect('dismissed', () => {
            if (this._activeToast === toast) this._activeToast = null;
        });
        this._window.add_toast(toast);
    }

    get _review() { return this._installReview?.reviewed ?? null; }

    get _sourceReview() { return this._sourceFlow?.reviewed ?? null; }

    _invalidateReview() { this._installReview?.invalidate(); }

    _syncApplySensitive() { this._installReview?.syncApplySensitive(); }

    _clearReview(message) { this._installReview.clear(message); }

    _selectedListRow() {
        const uuid = this._selectedSource?.uuid;
        return uuid === undefined ? null : this._sourceRowsByUuid.get(uuid) ?? null;
    }

    _sourceTitleFor(uuid) {
        const source = this._selectedSource?.uuid === uuid ? this._selectedSource : this._sourceRowsByUuid.get(uuid) ?? {uuid};
        return sourceTitle(source);
    }

    get _busy() { return this._operation?.busy ?? false; }
    get _applying() { return this._operation?.applying ?? false; }
    get _closed() { return this._operation?.isClosed ?? true; }
    get _operationKind() { return this._operation?.kind ?? null; }
    get _cancellable() { return this._operation?.cancellable ?? null; }
    get _refreshQueued() { return this._operation?.hasQueuedRefresh ?? false; }
    get _popAfterApply() { return this._operation?.hasQueuedPop ?? false; }

    _setBusy(busy) {
        for (const widget of [this._retry, this._addButton, this._url, this._notifyChoice, this._autoChoice]) widget.set_sensitive(!busy);
        this._installReview.syncControls();
        const cancellableRead = busy && !this._applying;
        this._cancelButton.set_sensitive(cancellableRead && this._operationKind === 'refresh');
        this._cancelButton.set_visible(cancellableRead && this._operationKind === 'refresh');
        this._addCancelButton.set_sensitive(cancellableRead && this._operationKind === 'preview');
        this._addCancelButton.set_visible(cancellableRead && this._operationKind === 'preview');
        this._sourcePreviewCancel.set_sensitive(cancellableRead && this._operationKind === 'source-preview');
        this._sourcePreviewCancel.set_visible(cancellableRead && this._operationKind === 'source-preview');
        this._sourceFlow.syncControls();
    }

    _cancelRead(message) {
        if (!this._busy || this._applying) return;
        this._cancellable?.cancel();
        if (this._operationKind === 'refresh') {
            this._status.set_label('Refresh cancelled. Existing source rows are unchanged.');
            this._status.set_visible(true);
        }
        else if (this._operationKind === 'preview') {
            this._reviewLabel.set_label(message);
            this._reviewLabel.set_visible(true);
            this._reviewStatus.set_label('');
            this._reviewStatus.set_visible(false);
        }
        else if (this._operationKind === 'source-preview') {
            this._sourceReviewLabel.set_label('');
            this._sourceReviewStatus.set_label(message);
            this._sourceReviewStatus.set_visible(true);
            this._sourceTechnical.set_visible(false);
        }
    }

    _syncPreviewButton() { this._installReview?.syncPreviewButton(); }

    async _exclusive(kind, action) {
        const cancellable = new Gio.Cancellable();
        const operation = this._operation;
        const token = operation.begin(kind, cancellable);
        if (token === null) return;
        const mutating = token.mutating;
        // Disable the ordinary native close affordance before a mutation starts.
        // This is not a host-lifetime guarantee: GNOME can still end the
        // preferences service independently, so Rust state and recovery remain authoritative.
        let restoreDeletable = null;
        if (mutating) {
            restoreDeletable = this._window.get_deletable();
            this._window.set_deletable(false);
            for (const page of [this._addNavigationPage, this._detailPage]) page.set_can_pop(false);
        }
        if (kind === 'apply') {
            this._reviewStatus.set_label('Installation in progress. Waiting for the result; do not close this window until it finishes.');
            this._reviewStatus.set_visible(true);
        }
        this._setBusy(true);
        try { await action(cancellable); }
        finally {
            const requests = operation.finish(token);
            if (requests !== null && this._operation === operation) {
                if (restoreDeletable !== null) this._window.set_deletable(restoreDeletable);
                for (const page of [this._addNavigationPage, this._detailPage]) page.set_can_pop(true);
                if (!this._closed) {
                    this._setBusy(false);
                    if (requests.refresh) {
                        this._refreshIdle = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
                            this._refreshIdle = 0;
                            if (!this._closed) this._refresh();
                            return GLib.SOURCE_REMOVE;
                        });
                    }
                    if (requests.pop) this._popSubpage();
                }
            }
        }
    }

    get _rows() { return this._sourceList.rows; }
    get _rowSources() { return this._sourceList.sources; }
    get _snapshots() { return this._sourceList.sourceSnapshots; }
    get _sourceRowsByUuid() { return this._sourceList.sourceLookup; }

    _createSourceRow(row) {
        return createSourceListRow(createOverviewSourceRow, row, source => this._openSource(this._sourceRowsByUuid.get(source.uuid) ?? source));
    }

    _openSource(row) {
        if (this._activeSubpage === this._detailPage && this._selectedSource?.uuid === row.uuid) return;
        if (this._activeSubpage === this._addNavigationPage) return;
        // Row activation is only available from the list page. Callers must finish
        // the native Back transition before activating another source row.
        if (this._activeSubpage !== null) return;
        this._selectedSource = row;
        this._sourceFlow.prepareSelection();
        this._status.set_label('');
        this._status.set_visible(false);
        this._technicalExpander.set_expanded(false);
        this._detailPage.set_title(sourceTitle(row));
        this._detailSummary.set_title(sourceTitle(row));
        this._detailText.set_label(sourceSummary(row));
        this._technicalText.set_label(sourceTechnicalDetails(row));
        this._sourceFlow.syncControls();
        this._window.push_subpage(this._detailPage);
    }

    _popSubpage() {
        if (this._applying) return false;
        this._window.pop_subpage();
        return true;
    }

    _leaveSubpage(page) {
        if (this._applying) return;
        if (page === this._addNavigationPage && (this._review !== null || this._operationKind === 'preview')) {
            if (this._operationKind === 'preview') this._cancellable?.cancel();
            this._clearReview('Review closed. No source was added.');
        }
        if (page === this._detailPage) {
            if (this._operationKind === 'source-preview') this._cancellable?.cancel();
            if (this._sourceReview !== null || this._operationKind === 'source-preview')
                this._sourceFlow.clear('Source review closed. No source action was applied.');
            this._selectedSource = null;
        }
    }

    async _refresh() {
        await this._exclusive('refresh', async cancellable => {
            try {
                const rows = await readView(executablePath, 'sources', cancellable);
                if (this._closed || cancellable.is_cancelled()) return;
                const previousListSnapshot = this._sourceList.fingerprint();
                const nextListSnapshot = JSON.stringify(rows.map(sourceSnapshot)
                    .sort((left, right) => left.localeCompare(right)));
                this._sourceFlow.completeListRefresh(previousListSnapshot !== nextListSnapshot);
                // Keep a review only when its exact target still has the snapshot that was reviewed.
                const reviewed = this._sourceReview;
                const reviewedIndex = reviewed === null ? -1 : rows.findIndex(row => row.uuid === reviewed.uuid);
                const keepReview = reviewedIndex >= 0 && sourceSnapshot(rows[reviewedIndex]) === this._sourceFlow.reviewedSnapshot;
                const selectedUuid = this._selectedSource?.uuid;
                const previousSelectedSnapshot = selectedUuid === undefined ? undefined : this._snapshots.get(selectedUuid);
                const focus = this._window.get_focus();
                const listChange = this._sourceList.reconcile(rows, {
                    add: row => this._group.add(row),
                    create: row => this._createSourceRow(row),
                    isFocused: row => row === focus || focus?.is_ancestor(row) === true,
                    remove: row => this._group.remove(row),
                }, sourceTitle, sourceSummary);
                if (listChange.previousFingerprint !== previousListSnapshot || listChange.nextFingerprint !== nextListSnapshot)
                    throw new Error('Tracked source list fingerprint changed during refresh.');
                const removedFocusIndex = listChange.removedFocusIndex;
                if (this._selectedSource) {
                    const selected = this._sourceRowsByUuid.get(this._selectedSource.uuid);
                    if (selected) {
                        this._selectedSource = selected;
                        this._detailSummary.set_title(sourceTitle(selected));
                        this._detailPage.set_title(sourceTitle(selected));
                        this._detailText.set_label(sourceSummary(selected));
                        this._technicalText.set_label(sourceTechnicalDetails(selected));
                        if (reviewed === null && this._sourceFlow.resultMessage === null && previousSelectedSnapshot !== this._snapshots.get(selected.uuid))
                            this._sourceFlow.clear('');
                    } else {
                        this._selectedSource = null;
                        this._detailText.set_label('This source is no longer tracked. Return to the extension list.');
                        this._sourceFlow.clear(this._sourceFlow.resultMessage ?? '');
                        for (const button of [this._detailNotify, this._detailAuto, this._detailRemove]) button.set_sensitive(false);
                    }
                }
                if (reviewed !== null) {
                    if (keepReview) this._selectedSource = rows[reviewedIndex];
                    else this._sourceFlow.clear('Source changed or is no longer tracked since review. Review the action again; nothing was applied.');
                }
                this._status.set_label(rows.length === 0 ? '' : `${rows.length} tracked ${rows.length === 1 ? 'extension' : 'extensions'}`);
                this._status.set_visible(rows.length > 0);
                this._emptyGuidance.set_visible(rows.length === 0);
                if (this._sourceFlow.resultMessage !== null && this._selectedSource === null) {
                    this._status.set_label(this._sourceFlow.resultMessage);
                    this._status.set_visible(true);
                }
                if (removedFocusIndex >= 0) {
                    this._sourceList.focusFallback(removedFocusIndex, this._addButton).grab_focus();
                }
                this._sourceFlow.syncControls();
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) {
                    this._status.set_label(`Could not refresh tracked sources. ${plain(error.message ?? error)}`);
                    this._status.set_visible(true);
                }
            }
        });
    }

    _previewInstall() { return this._installReview.preview(); }

    _applyInstall() { return this._installReview.apply(); }
}
