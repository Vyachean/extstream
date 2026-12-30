import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import Pango from 'gi://Pango';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import {executablePath} from './config.js';
import {applyInstall, applySourceAction, isValidRepositoryUrl, previewInstall, previewSourceAction, readView, sourceSummary, sourceTechnicalDetails, sourceTitle} from './client.js';

const SOURCE_ACTION_LABEL = {notify: 'Notify me', auto: 'Apply automatically', remove: 'Stop tracking'};
const SOURCE_ACTION_EFFECT = {
    notify: 'Notify mode asks for your approval before future deliveries. Pending or installed content is not changed.',
    auto: 'Automatic mode lets future compatible verified releases be delivered without prompts.',
    remove: 'Stop tracking this source only. Installed extension files and settings are kept.',
};
const SOURCE_ACTION_DONE = {notify: 'Notify mode set', auto: 'Automatic mode set', remove: 'Tracking stopped; installed files kept'};

function plain(value) { return String(value); }
function normalizeUrl(value) {
    const input = value.trim();
    const match = /^https:\/\/github\.com\/([^/?#]+)\/([^/?#]+)\/?$/i.exec(input);
    if (!match) throw new Error('Enter a GitHub repository URL such as https://github.com/owner/repository.');
    return `https://github.com/${match[1].toLowerCase()}/${match[2].toLowerCase()}`;
}
function sourceSnapshot(row) {
    return JSON.stringify([row.url, row.mode, row.installed_version, row.available_version, row.state]);
}
function sourceActionDetails(preview) {
    const flag = value => value ? 'yes' : 'no';
    const restrictions = preview.restrictions.length === 0 ? 'none' : preview.restrictions.map(item => `- ${plain(item)}`).join('\n');
    return [
        `Action: ${SOURCE_ACTION_LABEL[preview.action]}`,
        `UUID: ${preview.uuid}`,
        `Repository URL: ${preview.repository_url}`,
        `Repository ID: ${preview.repository_id}`,
        `Owner ID: ${preview.owner_id}`,
        `Accepted release: ${preview.release_tag} (ID ${preview.release_id})`,
        `Asset ID: ${preview.asset_id}`,
        `Published digest: ${preview.digest}`,
        `Current mode: ${preview.current_mode}`,
        `Pending delivery: ${flag(preview.pending)}`,
        `Previous tree recorded: ${flag(preview.has_previous)}`,
        `Verified installed baseline: ${flag(preview.verified_baseline)}`,
        `Restrictions: ${restrictions}`,
        preview.warning ? `Warning: ${preview.warning}` : '',
    ].filter(Boolean).join('\n');
}
function installPreviewDetails(preview) {
    return [
        `UUID: ${preview.uuid}`,
        `Repository URL: ${preview.repository_url}`,
        `Repository ID: ${preview.repository_id}`,
        `Owner ID: ${preview.owner_id}`,
        `Release tag: ${preview.release_tag}`,
        `Release ID: ${preview.release_id}`,
        `Asset: ${preview.asset_name}`,
        `Asset ID: ${preview.asset_id}`,
        `Published digest: ${preview.digest}`,
        `GNOME major: ${preview.gnome_major}`,
    ].join('\n');
}
function restrictionSummary(restrictions) {
    return restrictions.map(reason => {
        if (reason === 'pending delivery blocks automatic mode' || reason === 'pending delivery blocks source removal')
            return 'Pending delivery must finish before this change can be made.';
        if (reason === 'recorded previous tree blocks source removal')
            return 'A recorded previous extension tree must be resolved before tracking can stop.';
        if (reason === 'automatic mode requires a verified installed baseline')
            return 'A verified installed baseline is required before automatic delivery can be enabled.';
        return `This change is blocked: ${plain(reason)}.`;
    }).join('\n');
}

export default class ExtstreamPreferences extends ExtensionPreferences {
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
        this._closed = false;
        this._busy = false;
        this._applying = false;
        this._cancellable = null;
        this._review = null;
        this._sourceReview = null;
        this._sourceReviewSnapshot = null;
        this._sourceActionResult = null;
        this._sourceActionResultKind = null;
        this._sourceActionResultRefreshPending = false;
        this._snapshots = new Map();
        this._sourceRowsByUuid = new Map();
        this._rows = [];
        this._refreshQueued = false;
        this._refreshIdle = 0;
        this._activeSubpage = null;
        this._shownSubpage = null;
        this._popAfterApply = false;
        this._activeToast = null;

        this._page = new Adw.PreferencesPage({title: 'Extensions', icon_name: 'view-list-symbolic'});
        this._group = new Adw.PreferencesGroup({title: 'Tracked extensions'});
        this._status = new Gtk.Label({label: 'Loading tracked sources…', xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._status.set_margin_top(8);
        this._status.set_margin_bottom(8);
        this._retry = new Gtk.Button({icon_name: 'view-refresh-symbolic', tooltip_text: 'Refresh extension list'});
        this._retry.update_property([Gtk.AccessibleProperty.LABEL], ['Refresh extension list']);
        this._retry.connect('clicked', () => this._refresh());
        this._addButton = new Gtk.Button({label: 'Add extension…'});
        this._addButton.add_css_class('suggested-action');
        this._addButton.connect('clicked', () => {
            if (this._activeSubpage === null && !this._applying) {
                this._sourceActionResult = null;
                this._sourceActionResultKind = null;
                this._sourceActionResultRefreshPending = false;
                this._status.set_label('');
                this._status.set_visible(false);
                this._clearReview('');
                this._window.push_subpage(this._addNavigationPage);
            }
        });
        const sourceHeader = new Gtk.Box({orientation: Gtk.Orientation.HORIZONTAL, spacing: 6});
        sourceHeader.append(this._addButton);
        sourceHeader.append(this._retry);
        this._group.set_header_suffix(sourceHeader);
        this._emptyGuidance = new Gtk.Label({label: 'No tracked extensions yet. Choose “Add extension…” to review a GitHub release.',
            xalign: 0, wrap: true, selectable: true, use_markup: false, visible: false});
        this._emptyGuidance.set_margin_top(8);
        this._emptyGuidance.set_margin_bottom(8);
        this._group.add(this._emptyGuidance);
        this._cancelButton = new Gtk.Button({label: 'Cancel', halign: Gtk.Align.START, sensitive: false});
        this._cancelButton.connect('clicked', () => {
            this._cancellable?.cancel();
            if (this._operationKind === 'preview') this._reviewLabel.set_label('Preview cancelled. No source was added.');
            else if (this._operationKind === 'source-preview') this._sourceReviewLabel.set_label('Source preview cancelled. No source action was applied.');
            else if (this._operationKind === 'refresh') {
                this._status.set_label('Refresh cancelled. Existing source rows are unchanged.');
                this._status.set_visible(true);
            }
        });
        this._cancelButton.set_visible(false);
        this._group.add(this._status);
        this._group.add(this._cancelButton);
        this._page.add(this._group);

        this._addGroup = new Adw.PreferencesGroup({title: 'Repository', description: 'Review the verified release before adding this extension.'});
        this._url = new Adw.EntryRow({title: 'GitHub repository URL', hexpand: true});
        this._url.connect('changed', () => {
            // A changed add target must not leave a source review on screen that no longer matches the add flow.
            if (this._sourceReview !== null) this._clearSourceReview('Repository URL changed. Choose the source action again to review it.');
            this._invalidateReview();
            this._syncPreviewButton();
        });
        this._url.set_show_apply_button(false);
        this._url.set_activates_default(true);
        this._url.set_input_purpose(Gtk.InputPurpose.URL);
        this._addGroup.add(this._url);
        this._urlMessage = new Gtk.Label({label: '', xalign: 0, wrap: true, use_markup: false, visible: false});
        this._addGroup.add(this._urlMessage);
        this._previewButton = new Gtk.Button({label: 'Review release'});
        this._previewButton.add_css_class('suggested-action');
        this._previewButton.connect('clicked', () => this._previewInstall());
        this._addCancelButton = new Gtk.Button({label: 'Cancel', visible: false});
        this._addCancelButton.connect('clicked', () => this._cancelRead('Preview cancelled. No source was added.'));
        this._previewActions = new Gtk.Box({orientation: Gtk.Orientation.HORIZONTAL, spacing: 8, halign: Gtk.Align.END});
        this._previewActions.append(this._addCancelButton);
        this._previewActions.append(this._previewButton);
        this._addGroup.add(this._previewActions);
        this._syncPreviewButton();
        this._reviewLabel = new Gtk.Label({label: '', xalign: 0, wrap: true, selectable: true, use_markup: false, visible: false});
        this._reviewLabel.set_margin_top(6);
        this._reviewLabel.set_margin_bottom(6);
        this._addGroup.add(this._reviewLabel);
        this._reviewTechnical = new Adw.ExpanderRow({title: 'Technical details', visible: false});
        this._reviewTechnicalText = new Gtk.Label({xalign: 0, wrap: true, wrap_mode: Pango.WrapMode.WORD_CHAR, hexpand: true, selectable: true, use_markup: false});
        this._reviewTechnical.add_row(new Adw.PreferencesRow({child: this._reviewTechnicalText}));
        this._addGroup.add(this._reviewTechnical);
        this._notifyChoice = new Gtk.CheckButton();
        this._autoChoice = new Gtk.CheckButton();
        this._autoChoice.set_group(this._notifyChoice);
        this._notifyChoice.connect('toggled', () => this._syncApplySensitive());
        this._autoChoice.connect('toggled', () => this._syncApplySensitive());
        this._notifyRow = new Adw.ActionRow({title: 'Notify me (recommended)', subtitle: 'Ask before future deliveries.', use_markup: false, visible: false});
        this._notifyRow.add_suffix(this._notifyChoice);
        this._notifyRow.set_activatable_widget(this._notifyChoice);
        this._autoRow = new Adw.ActionRow({title: 'Apply automatically', subtitle: 'Authorize future verified releases during scheduled checks.', use_markup: false, visible: false});
        this._autoRow.add_suffix(this._autoChoice);
        this._autoRow.set_activatable_widget(this._autoChoice);
        this._addGroup.add(this._notifyRow);
        this._addGroup.add(this._autoRow);
        this._applyButton = new Gtk.Button({label: 'Add extension', halign: Gtk.Align.START, sensitive: false});
        this._applyButton.add_css_class('suggested-action');
        this._applyButton.set_visible(false);
        this._applyButton.connect('clicked', () => this._applyInstall());
        this._cancelReviewButton = new Gtk.Button({label: 'Cancel review', sensitive: false});
        this._cancelReviewButton.set_visible(false);
        this._cancelReviewButton.connect('clicked', () => this._clearReview('Review cancelled. No source was added.'));
        this._addActions = new Gtk.Box({orientation: Gtk.Orientation.HORIZONTAL, spacing: 8, halign: Gtk.Align.END});
        this._addActions.append(this._cancelReviewButton);
        this._addActions.append(this._applyButton);
        this._addGroup.add(this._addActions);
        this._reviewStatus = new Gtk.Label({label: '', xalign: 0, wrap: true, selectable: true, use_markup: false, visible: false});
        this._addGroup.add(this._reviewStatus);

        this._sourceGroup = new Adw.PreferencesGroup({title: 'Review change', description: 'Confirm the change to apply it.'});
        this._sourceReviewLabel = new Gtk.Label({label: '', xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._sourceReviewLabel.set_margin_top(6);
        this._sourceReviewLabel.set_margin_bottom(6);
        this._sourceGroup.add(this._sourceReviewLabel);
        this._sourceReviewStatus = new Gtk.Label({label: '', xalign: 0, wrap: true, selectable: true, use_markup: false, visible: false});
        this._sourceGroup.add(this._sourceReviewStatus);
        this._sourceTechnical = new Adw.ExpanderRow({title: 'Technical details', visible: false});
        this._sourceTechnicalText = new Gtk.Label({xalign: 0, wrap: true, wrap_mode: Pango.WrapMode.WORD_CHAR, hexpand: true, selectable: true, use_markup: false});
        this._sourceTechnical.add_row(new Adw.PreferencesRow({child: this._sourceTechnicalText}));
        this._sourceGroup.add(this._sourceTechnical);
        this._sourceConfirm = new Gtk.Button({label: 'Confirm change', sensitive: false});
        this._sourceConfirm.set_visible(false);
        this._sourceConfirm.connect('clicked', () => this._applySourceAction());
        this._sourceCancel = new Gtk.Button({label: 'Cancel', sensitive: false});
        this._sourceCancel.set_visible(false);
        this._sourceCancel.connect('clicked', () => this._clearSourceReview('Source review cancelled. No source action was applied.'));
        this._sourceActions = new Gtk.Box({orientation: Gtk.Orientation.HORIZONTAL, spacing: 8, halign: Gtk.Align.END});
        this._sourceActions.append(this._sourceCancel);
        this._sourceActions.append(this._sourceConfirm);
        this._sourceGroup.add(this._sourceActions);
        this._sourcePreviewCancel = new Gtk.Button({label: 'Cancel preview', halign: Gtk.Align.START, visible: false});
        this._sourcePreviewCancel.connect('clicked', () => this._cancelRead('Source action preview cancelled. No action was applied.'));
        this._sourceGroup.add(this._sourcePreviewCancel);
        this._sourceGroup.set_visible(false);

        const addPage = new Adw.PreferencesPage({title: 'Add extension'});
        this._addContentPage = addPage;
        addPage.add(this._addGroup);
        const detailPage = new Adw.PreferencesPage({title: 'Extension details'});
        this._detailContentPage = detailPage;
        this._detailSummary = new Adw.PreferencesGroup({title: 'Extension'});
        this._detailText = new Gtk.Label({xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._detailSummary.add(this._detailText);
        this._technicalExpander = new Adw.ExpanderRow({title: 'Technical details'});
        this._technicalText = new Gtk.Label({xalign: 0, wrap: true, wrap_mode: Pango.WrapMode.WORD_CHAR, hexpand: true, selectable: true, use_markup: false});
        this._technicalRow = new Adw.PreferencesRow({title: 'Source identity', child: this._technicalText});
        this._technicalExpander.add_row(this._technicalRow);
        this._detailSummary.add(this._technicalExpander);
        detailPage.add(this._detailSummary);
        this._detailActions = new Adw.PreferencesGroup({title: 'Update mode', description: 'Choose how future verified releases are delivered.'});
        this._detailNotify = new Gtk.Button({label: 'Choose', valign: Gtk.Align.CENTER});
        this._detailAuto = new Gtk.Button({label: 'Choose', valign: Gtk.Align.CENTER});
        this._detailNotifyRow = new Adw.ActionRow({title: 'Notify me', subtitle: 'Ask before installing future releases.', use_markup: false});
        this._detailAutoRow = new Adw.ActionRow({title: 'Apply automatically', subtitle: 'Install eligible verified releases during scheduled checks.', use_markup: false});
        this._detailNotifyRow.add_suffix(this._detailNotify);
        this._detailAutoRow.add_suffix(this._detailAuto);
        this._detailNotifyRow.set_activatable_widget(this._detailNotify);
        this._detailAutoRow.set_activatable_widget(this._detailAuto);
        this._detailNotify.connect('clicked', () => this._beginSourceAction('notify'));
        this._detailAuto.connect('clicked', () => this._beginSourceAction('auto'));
        this._detailActions.add(this._detailNotifyRow);
        this._detailActions.add(this._detailAutoRow);
        detailPage.add(this._detailActions);
        detailPage.add(this._sourceGroup);
        this._detailDanger = new Adw.PreferencesGroup({title: 'Stop tracking'});
        this._detailRemove = new Gtk.Button({label: 'Stop tracking…', css_classes: ['destructive-action']});
        this._detailRemoveRow = new Adw.ActionRow({title: 'Remove this source', subtitle: 'Keeps the installed extension files and settings.', use_markup: false});
        this._detailRemoveRow.add_suffix(this._detailRemove);
        this._detailRemoveRow.set_activatable_widget(this._detailRemove);
        this._detailRemove.connect('clicked', () => this._beginSourceAction('remove'));
        this._detailDanger.add(this._detailRemoveRow);
        detailPage.add(this._detailDanger);
        this._addToolbarView = new Adw.ToolbarView();
        this._addHeaderBar = new Adw.HeaderBar();
        this._addToolbarView.add_top_bar(this._addHeaderBar);
        this._addToolbarView.set_content(addPage);
        this._detailToolbarView = new Adw.ToolbarView();
        this._detailHeaderBar = new Adw.HeaderBar();
        this._detailToolbarView.add_top_bar(this._detailHeaderBar);
        this._detailToolbarView.set_content(detailPage);
        this._addNavigationPage = new Adw.NavigationPage({title: 'Add extension', child: this._addToolbarView});
        this._detailPage = new Adw.NavigationPage({title: 'Extension details', child: this._detailToolbarView});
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
        if (this._applying) {
            this._status.set_label('An operation is still running. Wait for its result before closing this window.');
            return true;
        }
        this._closed = true;
        if (this._timer) GLib.Source.remove(this._timer);
        this._timer = 0;
        if (this._refreshIdle) GLib.Source.remove(this._refreshIdle);
        this._refreshIdle = 0;
        this._refreshQueued = false;
        this._review = null;
        this._sourceReview = null;
        this._cancellable?.cancel();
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

    _setBusy(busy) {
        this._busy = busy;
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
        if (this._closed) return;
        if (this._busy) {
            if (kind === 'refresh') this._refreshQueued = true;
            return;
        }
        const mutating = kind === 'apply' || kind === 'source-apply';
        this._applying = mutating;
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
        const cancellable = new Gio.Cancellable();
        this._cancellable = cancellable;
        this._operationKind = kind;
        this._setBusy(true);
        try { await action(cancellable); }
        finally {
            this._applying = false;
            this._operationKind = null;
            if (restoreDeletable !== null) this._window.set_deletable(restoreDeletable);
            for (const page of [this._addNavigationPage, this._detailPage]) page.set_can_pop(true);
            if (this._cancellable === cancellable) this._cancellable = null;
            if (!this._closed) {
                this._setBusy(false);
                if (this._refreshQueued) {
                    this._refreshQueued = false;
                    this._refreshIdle = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
                        this._refreshIdle = 0;
                        if (!this._closed) this._refresh();
                        return GLib.SOURCE_REMOVE;
                    });
                }
                if (this._popAfterApply) {
                    this._popAfterApply = false;
                    this._popSubpage();
                }
            }
        }
    }

    _createSourceRow(row) {
        const item = new Adw.ActionRow({use_markup: false});
        item.set_title(sourceTitle(row));
        item.set_subtitle(sourceSummary(row));
        item.set_title_lines(1);
        item.set_subtitle_lines(1);
        item.set_tooltip_text(`${sourceTitle(row)}\n${sourceSummary(row)}`);
        item.add_suffix(new Gtk.Image({icon_name: 'go-next-symbolic', valign: Gtk.Align.CENTER}));
        item.set_activatable(true);
        item.connect('activated', () => this._openSource(this._sourceRowsByUuid.get(row.uuid) ?? row));
        return {row: item, source: row};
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
            this._sourceReviewStatus.set_label(`Already using ${SOURCE_ACTION_LABEL[action]}. No action is needed.`);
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
        this._sourceReviewLabel.set_label(`Checking ${SOURCE_ACTION_LABEL[action]}…`);
        this._sourceReviewStatus.set_label('');
        this._sourceReviewStatus.set_visible(false);
        this._sourceGroup.set_visible(true);
        await this._exclusive('source-preview', async cancellable => {
            try {
                const preview = await previewSourceAction(executablePath, uuid, action, cancellable);
                if (this._closed || cancellable.is_cancelled()) return;
                this._sourceReview = preview;
                this._sourceReviewSnapshot = snapshot;
                this._sourceReviewLabel.set_label(SOURCE_ACTION_EFFECT[preview.action]);
                this._sourceTechnicalText.set_label(sourceActionDetails(preview));
                this._sourceTechnical.set_visible(true);
                this._sourceConfirm.set_label(preview.action === 'remove' ? 'Stop tracking' : SOURCE_ACTION_LABEL[preview.action]);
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
                this._sourceActionResult = `${SOURCE_ACTION_DONE[result.action]} for ${sourceTitle(resultSource)}.`;
                this._sourceActionResultKind = 'success';
                this._sourceActionResultRefreshPending = true;
                this._clearSourceReview(this._sourceActionResult);
                this._showToast(this._sourceActionResult);
                if (result.action === 'remove') this._popAfterApply = true;
                this._refreshQueued = true;
            } catch (error) {
                if (this._closed) return;
                this._sourceActionResult = `Could not confirm source action. Do not retry automatically. ${plain(error.message ?? error)}`;
                this._sourceActionResultKind = 'uncertain';
                this._sourceActionResultRefreshPending = false;
                this._clearSourceReview(this._sourceActionResult);
                this._showToast('Source action needs attention');
                this._refreshQueued = true;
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
                this._popAfterApply = true;
                this._showToast('Extension added');
                this._refreshQueued = true;
            } catch (error) {
                this._review = null;
                this._setMode(0);
                this._reviewLabel.set_label('');
                this._reviewLabel.set_visible(false);
                this._syncApplySensitive();
                this._cancelReviewButton.set_sensitive(false);
                if (!this._closed) {
                    this._reviewStatus.set_label(`Could not confirm installation. Do not retry automatically. ${plain(error.message ?? error)} Inspect with extstream list and extstream doctor.`);
                    this._refreshQueued = true;
                }
            }
        });
    }
}
