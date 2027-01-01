import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {executablePath} from './config.js';
import {applyInstall, applySourceAction, isValidRepositoryUrl, previewInstall, previewSourceAction, readView, sourceSummary, sourceTechnicalDetails, sourceTitle} from './client.js';
import {installPreviewDetails, normalizeUrl, plain, restrictionSummary, sourceActionDetails, sourceActionDone, sourceActionEffect, sourceActionLabel, sourceSnapshot} from './preferences-presentation.js';
import {createAddReviewView} from './preferences-add-view.js';
import {createOverviewView, createSourceRow as createOverviewSourceRow} from './preferences-overview.js';
import {createSourceDetailsView} from './preferences-source-view.js';
import {PreferencesOperation} from './preferences-operation.js';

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
        this._sourceActionResult = null;
        this._sourceActionResultKind = null;
        this._sourceActionResultRefreshPending = false;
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
        this._review = null;
        this._sourceReview = null;
        this._sourceReviewSnapshot = null;
        this._sourceActionResult = null;
        this._sourceActionResultKind = null;
        this._sourceActionResultRefreshPending = false;
        this._snapshots = new Map();
        this._sourceRowsByUuid = new Map();
        this._rows = [];
        this._refreshIdle = 0;
        this._activeSubpage = null;
        this._shownSubpage = null;
        this._activeToast = null;

        const overview = createOverviewView({
            onRefresh: () => this._refresh(),
            onAdd: () => {
                if (this._activeSubpage === null && !this._applying) {
                    this._sourceActionResult = null;
                    this._sourceActionResultKind = null;
                    this._sourceActionResultRefreshPending = false;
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
                if (this._sourceReview !== null) this._clearSourceReview('Repository URL changed. Choose the source action again to review it.');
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
        this._addContentPage = add.page;
        this._addToolbarView = add.toolbarView;
        this._addHeaderBar = add.headerBar;
        this._addNavigationPage = add.navigationPage;
        this._syncPreviewButton();

        const details = createSourceDetailsView({
            onAction: action => this._beginSourceAction(action),
            onConfirm: () => this._applySourceAction(),
            onCancel: () => this._clearSourceReview('Source review cancelled. No source action was applied.'),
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
        this._review = null;
        this._sourceReview = null;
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

    _invalidateReview() {
        this._review = null;
        this._syncApplySensitive();
        this._cancelReviewButton.set_sensitive(false);
        this._setMode(0);
        this._reviewLabel.set_label('');
        this._reviewLabel.set_visible(false);
        this._reviewTechnicalText.set_label('');
        this._reviewTechnical.set_expanded(false);
        this._reviewStatus.set_label('');
        this._reviewStatus.set_visible(false);
        this._reviewTechnical.set_visible(false);
        this._notifyRow.set_visible(false);
        this._autoRow.set_visible(false);
    }

    _syncApplySensitive() {
        if (this._applyButton) {
            this._applyButton.set_visible(this._review !== null);
            this._applyButton.set_sensitive(!this._busy && this._review !== null && [1, 2].includes(this._getMode()));
        }
        if (this._previewButton) this._previewButton.set_visible(this._review === null);
        if (this._cancelReviewButton) {
            this._cancelReviewButton.set_visible(this._review !== null);
            this._cancelReviewButton.set_sensitive(!this._busy && this._review !== null);
        }
    }

    _getMode() {
        if (this._autoChoice.get_active()) return 2;
        if (this._notifyChoice.get_active()) return 1;
        return 0;
    }

    _setMode(value) {
        if (value === 1) this._notifyChoice.set_active(true);
        else if (value === 2) this._autoChoice.set_active(true);
        else {
            this._notifyChoice.set_active(false);
            this._autoChoice.set_active(false);
        }
    }

    _clearReview(message) {
        this._review = null;
        this._setMode(0);
        this._reviewLabel.set_label('');
        this._reviewLabel.set_visible(false);
        this._reviewTechnicalText.set_label('');
        this._reviewTechnical.set_expanded(false);
        this._reviewStatus.set_label(message);
        this._reviewStatus.set_visible(Boolean(message));
        this._reviewTechnical.set_visible(false);
        this._notifyRow.set_visible(false);
        this._autoRow.set_visible(false);
        this._syncApplySensitive();
        this._cancelReviewButton.set_sensitive(false);
    }

    _forgetSourceReview(message) {
        this._sourceReview = null;
        this._sourceReviewSnapshot = null;
        this._sourceReviewLabel.set_label('');
        this._sourceReviewStatus.set_label(message);
        this._sourceReviewStatus.set_visible(Boolean(message));
        this._sourceTechnicalText.set_label('');
        this._sourceTechnical.set_visible(false);
        this._sourceTechnical.set_expanded(false);
        this._syncSourceControls();
    }

    _clearSourceReview(message) {
        this._forgetSourceReview(message);
    }

    _syncSourceControls() {
        if (!this._sourceConfirm) return;
        const reviewed = this._sourceReview;
        this._sourceReviewStatus.set_visible(this._sourceReviewStatus.get_label() !== '');
        this._sourceGroup.set_visible(reviewed !== null || this._operationKind === 'source-preview' || this._sourceReviewStatus.get_label() !== '');
        this._sourceConfirm.set_visible(reviewed !== null);
        this._sourceCancel.set_visible(reviewed !== null);
        this._sourceConfirm.set_sensitive(!this._busy && reviewed !== null && reviewed.restrictions.length === 0);
        this._sourceCancel.set_sensitive(!this._busy && reviewed !== null);
        const selected = this._selectedSource?.uuid;
        const available = selected !== undefined && this._sourceRowsByUuid.has(selected);
        for (const button of [this._detailNotify, this._detailAuto, this._detailRemove]) button?.set_sensitive(!this._busy && available);
        if (available) {
            const mode = this._sourceRowsByUuid.get(selected).mode;
            this._detailNotify.set_label(mode === 'notify' ? 'Current' : 'Choose');
            this._detailAuto.set_label(mode === 'auto' ? 'Current' : 'Choose');
            this._detailNotify.remove_css_class('suggested-action');
            this._detailAuto.remove_css_class('suggested-action');
            if (mode !== 'notify') this._detailNotify.add_css_class('suggested-action');
            if (mode !== 'auto') this._detailAuto.add_css_class('suggested-action');
        }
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
        this._syncPreviewButton();
        this._syncApplySensitive();
        this._cancelReviewButton.set_sensitive(!busy && this._review !== null);
        const cancellableRead = busy && !this._applying;
        this._cancelButton.set_sensitive(cancellableRead && this._operationKind === 'refresh');
        this._cancelButton.set_visible(cancellableRead && this._operationKind === 'refresh');
        this._addCancelButton.set_sensitive(cancellableRead && this._operationKind === 'preview');
        this._addCancelButton.set_visible(cancellableRead && this._operationKind === 'preview');
        this._sourcePreviewCancel.set_sensitive(cancellableRead && this._operationKind === 'source-preview');
        this._sourcePreviewCancel.set_visible(cancellableRead && this._operationKind === 'source-preview');
        this._syncSourceControls();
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

    _syncPreviewButton() {
        if (!this._previewButton) return;
        let valid = false;
        try { valid = isValidRepositoryUrl(normalizeUrl(this._url.get_text())); } catch (_) { valid = false; }
        this._previewButton.set_sensitive(!this._busy && valid);
        if (this._urlMessage) {
            const invalid = this._url.get_text().trim().length > 0 && !valid;
            this._urlMessage.set_label('Enter a GitHub repository URL such as https://github.com/owner/repository.');
            this._urlMessage.set_visible(invalid);
        }
    }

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

    _createSourceRow(row) {
        return createOverviewSourceRow(row, source => this._openSource(this._sourceRowsByUuid.get(source.uuid) ?? source));
    }

    _openSource(row) {
        if (this._activeSubpage === this._detailPage && this._selectedSource?.uuid === row.uuid) return;
        if (this._activeSubpage === this._addNavigationPage) return;
        // Row activation is only available from the list page. Callers must finish
        // the native Back transition before activating another source row.
        if (this._activeSubpage !== null) return;
        this._selectedSource = row;
        this._sourceActionResult = null;
        this._sourceActionResultKind = null;
        this._sourceActionResultRefreshPending = false;
        this._status.set_label('');
        this._status.set_visible(false);
        this._technicalExpander.set_expanded(false);
        this._detailPage.set_title(sourceTitle(row));
        this._detailSummary.set_title(sourceTitle(row));
        this._detailText.set_label(sourceSummary(row));
        this._technicalText.set_label(sourceTechnicalDetails(row));
        this._sourceReview = null;
        this._sourceReviewSnapshot = null;
        this._sourceReviewLabel.set_label('');
        this._sourceReviewStatus.set_label('');
        this._syncSourceControls();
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
                this._clearSourceReview('Source review closed. No source action was applied.');
            this._selectedSource = null;
            this._sourceReview = null;
            this._sourceReviewSnapshot = null;
        }
    }

    _beginSourceAction(action) {
        const row = this._selectedSource;
        if (!row || this._busy) return;
        this._sourceActionResult = null;
        if (action !== 'remove' && row.mode === action) {
            this._clearSourceReview('');
            this._sourceReviewStatus.set_label(`Already using ${sourceActionLabel(action)}. No action is needed.`);
            this._syncSourceControls();
            return;
        }
        this._previewSourceAction(row.uuid, action);
    }

    async _refresh() {
        await this._exclusive('refresh', async cancellable => {
            try {
                const rows = await readView(executablePath, 'sources', cancellable);
                if (this._closed || cancellable.is_cancelled()) return;
                const previousListSnapshot = JSON.stringify((this._rowSources ?? []).map(sourceSnapshot)
                    .sort((left, right) => left.localeCompare(right)));
                const nextListSnapshot = JSON.stringify(rows.map(sourceSnapshot)
                    .sort((left, right) => left.localeCompare(right)));
                if (this._sourceActionResultKind === 'success' && this._sourceActionResult !== null &&
                    !this._sourceActionResultRefreshPending &&
                    previousListSnapshot !== nextListSnapshot) {
                    this._sourceActionResult = null;
                    this._sourceActionResultKind = null;
                }
                this._sourceActionResultRefreshPending = false;
                // Keep a review only when its exact target still has the snapshot that was reviewed.
                const reviewed = this._sourceReview;
                const reviewedIndex = reviewed === null ? -1 : rows.findIndex(row => row.uuid === reviewed.uuid);
                const keepReview = reviewedIndex >= 0 && sourceSnapshot(rows[reviewedIndex]) === this._sourceReviewSnapshot;
                const selectedUuid = this._selectedSource?.uuid;
                const previousSelectedSnapshot = selectedUuid === undefined ? undefined : this._snapshots.get(selectedUuid);
                const oldRows = new Map((this._rowSources ?? []).map((row, index) => [row.uuid, this._rows[index]]));
                const byUuid = new Map(rows.map(row => [row.uuid, row]));
                const orderedRows = [
                    ...(this._rowSources ?? []).map(row => byUuid.get(row.uuid)).filter(Boolean),
                    ...rows.filter(row => !oldRows.has(row.uuid)),
                ];
                const removedRows = (this._rowSources ?? []).filter(row => !byUuid.has(row.uuid));
                const focus = this._window.get_focus();
                const removedFocusIndex = this._rows.findIndex(item => removedRows.some(row => oldRows.get(row.uuid) === item) && (item === focus || focus?.is_ancestor(item)));
                const priorOrder = (this._rowSources ?? []).map(row => row.uuid);
                const replacements = orderedRows.map(row => {
                    const item = oldRows.get(row.uuid);
                    if (item) {
                        item.set_title(sourceTitle(row));
                        item.set_subtitle(sourceSummary(row));
                        return {row: item, source: row};
                    }
                    return this._createSourceRow(row);
                });
                for (const row of removedRows) this._group.remove(oldRows.get(row.uuid));
                for (const item of replacements) if (!oldRows.has(item.source.uuid)) this._group.add(item.row);
                this._rows = replacements.map(item => item.row);
                this._rowSources = replacements.map(item => item.source);
                this._snapshots = new Map(rows.map(row => [row.uuid, sourceSnapshot(row)]));
                this._sourceRowsByUuid = new Map(rows.map(row => [row.uuid, row]));
                if (this._selectedSource) {
                    const selected = this._sourceRowsByUuid.get(this._selectedSource.uuid);
                    if (selected) {
                        this._selectedSource = selected;
                        this._detailSummary.set_title(sourceTitle(selected));
                        this._detailPage.set_title(sourceTitle(selected));
                        this._detailText.set_label(sourceSummary(selected));
                        this._technicalText.set_label(sourceTechnicalDetails(selected));
                        if (reviewed === null && this._sourceActionResult === null && previousSelectedSnapshot !== this._snapshots.get(selected.uuid))
                            this._clearSourceReview('');
                    } else {
                        this._selectedSource = null;
                        this._detailText.set_label('This source is no longer tracked. Return to the extension list.');
                        if (this._sourceActionResult === null) this._clearSourceReview('');
                        else this._forgetSourceReview(this._sourceActionResult);
                        for (const button of [this._detailNotify, this._detailAuto, this._detailRemove]) button.set_sensitive(false);
                    }
                }
                if (reviewed !== null) {
                    if (keepReview) this._selectedSource = rows[reviewedIndex];
                    else this._forgetSourceReview('Source changed or is no longer tracked since review. Review the action again; nothing was applied.');
                }
                this._status.set_label(rows.length === 0 ? '' : `${rows.length} tracked ${rows.length === 1 ? 'extension' : 'extensions'}`);
                this._status.set_visible(rows.length > 0);
                this._emptyGuidance.set_visible(rows.length === 0);
                if (this._sourceActionResult !== null && this._selectedSource === null) {
                    this._status.set_label(this._sourceActionResult);
                    this._status.set_visible(true);
                }
                if (removedFocusIndex >= 0) {
                    const fallback = this._rows[Math.min(removedFocusIndex, this._rows.length - 1)] ?? this._addButton;
                    fallback.grab_focus();
                }
                const retainedOrder = priorOrder.filter(uuid => byUuid.has(uuid));
                if (retainedOrder.some((uuid, index) => this._rowSources[index]?.uuid !== uuid))
                    throw new Error('Tracked source display order changed during refresh.');
                this._syncSourceControls();
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) {
                    this._status.set_label(`Could not refresh tracked sources. ${plain(error.message ?? error)}`);
                    this._status.set_visible(true);
                }
            }
        });
    }

    async _previewSourceAction(uuid, action) {
        if (this._busy || this._closed) return;
        const snapshot = this._snapshots.get(uuid);
        if (snapshot === undefined) {
            this._sourceReviewStatus.set_label('This source is no longer tracked. Refresh sources before reviewing it.');
            this._syncSourceControls();
            return;
        }
        this._sourceActionResult = null;
        this._sourceActionResultKind = null;
        this._sourceActionResultRefreshPending = false;
        this._clearReview('');
        this._forgetSourceReview('');
        this._sourceReviewLabel.set_label(`Checking ${sourceActionLabel(action)}…`);
        this._sourceReviewStatus.set_label('');
        this._sourceReviewStatus.set_visible(false);
        this._sourceGroup.set_visible(true);
        await this._exclusive('source-preview', async cancellable => {
            try {
                const preview = await previewSourceAction(executablePath, uuid, action, cancellable);
                if (this._closed || cancellable.is_cancelled()) return;
                this._sourceReview = preview;
                this._sourceReviewSnapshot = snapshot;
                this._sourceReviewLabel.set_label(sourceActionEffect(preview.action));
                this._sourceTechnicalText.set_label(sourceActionDetails(preview));
                this._sourceTechnical.set_visible(true);
                this._sourceConfirm.set_label(preview.action === 'remove' ? 'Stop tracking' : sourceActionLabel(preview.action));
                this._sourceConfirm.remove_css_class('destructive-action');
                this._sourceConfirm.remove_css_class('suggested-action');
                this._sourceConfirm.add_css_class(preview.action === 'remove' ? 'destructive-action' : 'suggested-action');
                this._sourceTechnical.set_expanded(false);
                this._sourceReviewStatus.set_label(preview.restrictions.length > 0
                    ? restrictionSummary(preview.restrictions) : 'Confirm to apply this change.');
                this._sourceReviewStatus.set_visible(true);
                this._syncSourceControls();
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) {
                    this._sourceReview = null;
                    this._sourceReviewSnapshot = null;
                    this._sourceReviewLabel.set_label('');
                    this._sourceReviewStatus.set_label(`Source action preview refused or failed. No source was changed. ${plain(error.message ?? error)}`);
                    this._sourceReviewStatus.set_visible(true);
                    this._syncSourceControls();
                }
            }
        });
    }

    async _applySourceAction() {
        // An inert or duplicate confirm event while an operation is running must not start another mutation.
        if (this._busy || this._closed) return;
        const reviewed = this._sourceReview;
        if (!reviewed) {
            this._sourceReviewStatus.set_label('Choose a source action and review it before confirming.');
            return;
        }
        if (reviewed.restrictions.length > 0) {
            this._sourceReviewStatus.set_label(restrictionSummary(reviewed.restrictions));
            return;
        }
        await this._exclusive('source-apply', async cancellable => {
            this._sourceReviewStatus.set_label('Source action in progress. Waiting for the result; do not close this window until it finishes.');
            try {
                const result = await applySourceAction(executablePath, reviewed, cancellable);
                if (this._closed) return;
                const resultSource = this._selectedSource?.uuid === result.uuid
                    ? this._selectedSource : this._sourceRowsByUuid.get(result.uuid) ?? {uuid: result.uuid};
                this._sourceActionResult = `${sourceActionDone(result.action)} for ${sourceTitle(resultSource)}.`;
                this._sourceActionResultKind = 'success';
                this._sourceActionResultRefreshPending = true;
                this._clearSourceReview(this._sourceActionResult);
                this._showToast(this._sourceActionResult);
                if (result.action === 'remove') this._operation.requestPop();
                this._operation.requestRefresh();
            } catch (error) {
                if (this._closed) return;
                this._sourceActionResult = `Could not confirm source action. Do not retry automatically. ${plain(error.message ?? error)}`;
                this._sourceActionResultKind = 'uncertain';
                this._sourceActionResultRefreshPending = false;
                this._clearSourceReview(this._sourceActionResult);
                this._showToast('Source action needs attention');
                this._operation.requestRefresh();
            }
        });
    }

    async _previewInstall() {
        let canonical;
        try { canonical = normalizeUrl(this._url.get_text()); }
        catch (error) {
            this._review = null;
            this._setMode(0);
            this._syncApplySensitive();
            this._cancelReviewButton.set_sensitive(false);
            this._reviewLabel.set_visible(false);
            this._reviewStatus.set_label(plain(error.message));
            this._reviewStatus.set_visible(true);
            return;
        }
        this._url.set_text(canonical);
        await this._exclusive('preview', async cancellable => {
            this._clearSourceReview('');
            this._review = null;
            this._syncApplySensitive();
            this._setMode(0);
            this._reviewLabel.set_label('');
            this._reviewLabel.set_visible(false);
            this._reviewTechnical.set_visible(false);
            this._notifyRow.set_visible(false);
            this._autoRow.set_visible(false);
            this._reviewStatus.set_label('Checking repository and release…');
            this._reviewStatus.set_visible(true);
            try {
                const preview = await previewInstall(executablePath, canonical, cancellable);
                if (this._closed || cancellable.is_cancelled() || this._url.get_text() !== canonical) return;
                this._review = preview;
                const scope = preview.registered_only ? `Registered source; current mode: ${preview.existing_mode}.` : 'New source.';
                this._reviewLabel.set_label(`${preview.display_name} · ${preview.release_tag}. ${scope}`);
                this._reviewLabel.set_visible(true);
                this._reviewTechnicalText.set_label(installPreviewDetails(preview));
                this._reviewTechnical.set_expanded(false);
                this._reviewTechnical.set_visible(true);
                this._notifyRow.set_visible(true);
                this._autoRow.set_visible(true);
                this._reviewStatus.set_label('');
                this._reviewStatus.set_visible(false);
                this._syncApplySensitive();
                this._cancelReviewButton.set_sensitive(true);
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) {
                    this._review = null;
                    this._setMode(0);
                    this._syncApplySensitive();
                    this._cancelReviewButton.set_sensitive(false);
                    this._reviewLabel.set_label('');
                    this._reviewLabel.set_visible(false);
                    this._reviewStatus.set_label(`${plain(error.message ?? error)} For managed, unmanaged, or ambiguous local extensions, use extstream install for the guided ownership decision.`);
                    this._reviewStatus.set_visible(true);
                }
            }
        });
    }

    async _applyInstall() {
        const reviewed = this._review;
        const selected = this._getMode();
        if (!reviewed || selected === 0) {
            this._reviewStatus.set_label('Choose Notify me or Apply automatically explicitly before confirming.');
            return;
        }
        const requestedMode = selected === 1 ? 'notify' : 'auto';
        await this._exclusive('apply', async cancellable => {
            try {
                const result = await applyInstall(executablePath, reviewed, requestedMode, cancellable);
                if (this._closed) return;
                this._review = null;
                this._setMode(0);
                this._reviewLabel.set_label('');
                this._reviewLabel.set_visible(false);
                this._reviewStatus.set_label(`Added ${result.uuid} at ${result.installed_tag} with ${result.mode} mode.`);
                this._syncApplySensitive();
                this._cancelReviewButton.set_sensitive(false);
                this._operation.requestPop();
                this._showToast('Extension added');
                this._operation.requestRefresh();
            } catch (error) {
                this._review = null;
                this._setMode(0);
                this._reviewLabel.set_label('');
                this._reviewLabel.set_visible(false);
                this._syncApplySensitive();
                this._cancelReviewButton.set_sensitive(false);
                if (!this._closed) {
                    this._reviewStatus.set_label(`Could not confirm installation. Do not retry automatically. ${plain(error.message ?? error)} Inspect with extstream list and extstream doctor.`);
                    this._operation.requestRefresh();
                }
            }
        });
    }
}
