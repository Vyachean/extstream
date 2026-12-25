import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import {executablePath} from './config.js';
import {applyInstall, applySourceAction, previewInstall, previewSourceAction, readView} from './client.js';

const SOURCE_ACTION_CHOICES = [
    {label: 'Choose action', action: null},
    {label: 'Notify me', action: 'notify'},
    {label: 'Apply automatically', action: 'auto'},
    {label: 'Stop tracking', action: 'remove'},
];
const SOURCE_ACTION_LABEL = {notify: 'Notify me', auto: 'Apply automatically', remove: 'Stop tracking'};
const SOURCE_ACTION_EFFECT = {
    notify: 'Notify mode asks for your approval before future deliveries. Pending or installed content is not changed.',
    auto: 'Automatic mode lets future compatible verified releases be delivered without prompts.',
    remove: 'Stop tracking this source only. Installed extension files and settings are kept.',
};
const SOURCE_ACTION_DONE = {notify: 'Notify mode set', auto: 'Automatic mode set', remove: 'Tracking stopped; installed files kept'};
const DEFAULT_SOURCE_REVIEW = 'Choose an action on a tracked source to review its identity here.';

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
function sourceDetail(row) {
    const value = item => item === null ? 'Unknown' : plain(item);
    return `URL: ${row.url}\nMode: ${row.mode}\nInstalled version: ${value(row.installed_version)}\nAvailable version: ${value(row.available_version)}\nState: ${row.state}`;
}
function sourceReviewText(preview) {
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
        SOURCE_ACTION_EFFECT[preview.action],
    ].filter(Boolean).join('\n');
}

export default class ExtstreamPreferences extends ExtensionPreferences {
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
        this._sourceReviewDropdown = null;
        this._sourceReviewSnapshot = null;
        this._snapshots = new Map();
        this._rows = [];
        this._dropdowns = [];
        this._refreshQueued = false;
        this._refreshIdle = 0;

        this._page = new Adw.PreferencesPage({title: 'Tracked extensions', icon_name: 'view-list-symbolic'});
        this._group = new Adw.PreferencesGroup({title: 'Sources', description: 'Source state is read from the Extstream command line.'});
        this._status = new Gtk.Label({label: 'Loading tracked sources…', xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._status.set_margin_top(8);
        this._status.set_margin_bottom(8);
        this._retry = new Gtk.Button({label: 'Refresh', halign: Gtk.Align.START});
        this._retry.connect('clicked', () => this._refresh());
        this._cancelButton = new Gtk.Button({label: 'Cancel current read or preview', halign: Gtk.Align.START, sensitive: false});
        this._cancelButton.connect('clicked', () => {
            this._cancellable?.cancel();
            if (this._operationKind === 'preview') this._reviewLabel.set_label('Preview cancelled. No source was added.');
            else if (this._operationKind === 'source-preview') this._sourceReviewLabel.set_label('Source preview cancelled. No source action was applied.');
            else if (this._operationKind === 'refresh') this._status.set_label('Refresh cancelled. Existing source rows are unchanged.');
        });
        this._group.add(this._status);
        this._group.add(this._retry);
        this._group.add(this._cancelButton);

        this._addGroup = new Adw.PreferencesGroup({title: 'Add source', description: 'Preview the exact release before choosing how updates may be delivered.'});
        this._url = new Gtk.Entry({placeholder_text: 'https://github.com/owner/repository', hexpand: true, activates_default: false});
        this._url.connect('changed', () => {
            // A changed add target must not leave a source review on screen that no longer matches the add flow.
            if (this._sourceReview !== null) this._clearSourceReview('Repository URL changed. Choose the source action again to review it.');
            this._invalidateReview();
        });
        const entryRow = new Adw.ActionRow({title: 'GitHub repository URL'});
        entryRow.add_suffix(this._url);
        entryRow.set_activatable_widget(this._url);
        this._addGroup.add(entryRow);
        this._previewButton = new Gtk.Button({label: 'Preview', halign: Gtk.Align.START});
        this._previewButton.connect('clicked', () => this._previewInstall());
        this._addGroup.add(this._previewButton);
        this._reviewLabel = new Gtk.Label({label: 'Preview a repository to review its release identity.', xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._reviewLabel.set_margin_top(6);
        this._reviewLabel.set_margin_bottom(6);
        this._addGroup.add(this._reviewLabel);
        this._mode = new Gtk.DropDown({model: Gtk.StringList.new(['Choose a mode', 'Notify me (recommended)', 'Apply automatically']), selected: 0});
        this._mode.connect('notify::selected', () => this._syncApplySensitive());
        this._modeRow = new Adw.ActionRow({title: 'Update mode', subtitle: 'Both modes install only the reviewed release now. Notify alerts for user-approved delivery; automatic authorizes future verified delivery during scheduled checks. Scheduling must be set up separately.', use_markup: false});
        this._modeRow.add_suffix(this._mode);
        this._addGroup.add(this._modeRow);
        this._applyButton = new Gtk.Button({label: 'Confirm and add source', halign: Gtk.Align.START, sensitive: false});
        this._applyButton.connect('clicked', () => this._applyInstall());
        this._addGroup.add(this._applyButton);
        this._cancelReviewButton = new Gtk.Button({label: 'Cancel review', halign: Gtk.Align.START, sensitive: false});
        this._cancelReviewButton.connect('clicked', () => this._clearReview('Review cancelled. No source was added.'));
        this._addGroup.add(this._cancelReviewButton);
        this._reviewStatus = new Gtk.Label({label: '', xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._addGroup.add(this._reviewStatus);

        this._sourceGroup = new Adw.PreferencesGroup({title: 'Source action', description: 'Choose an action on a tracked source row to review it. Nothing changes until you confirm.'});
        this._sourceReviewLabel = new Gtk.Label({label: DEFAULT_SOURCE_REVIEW, xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._sourceReviewLabel.set_margin_top(6);
        this._sourceReviewLabel.set_margin_bottom(6);
        this._sourceGroup.add(this._sourceReviewLabel);
        this._sourceConfirm = new Gtk.Button({label: 'Confirm source action', halign: Gtk.Align.START, sensitive: false});
        this._sourceConfirm.connect('clicked', () => this._applySourceAction());
        this._sourceGroup.add(this._sourceConfirm);
        this._sourceCancel = new Gtk.Button({label: 'Cancel source review', halign: Gtk.Align.START, sensitive: false});
        this._sourceCancel.connect('clicked', () => this._clearSourceReview('Source review cancelled. No source action was applied.'));
        this._sourceGroup.add(this._sourceCancel);
        this._sourceReviewStatus = new Gtk.Label({label: '', xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._sourceGroup.add(this._sourceReviewStatus);

        this._page.add(this._addGroup);
        this._page.add(this._sourceGroup);
        this._page.add(this._group);
        window.add(this._page);

        this._refresh();
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 30, () => {
            this._refresh();
            return this._closed ? GLib.SOURCE_REMOVE : GLib.SOURCE_CONTINUE;
        });
        window.connect('close-request', () => {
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
        });
    }

    _invalidateReview() {
        this._review = null;
        this._syncApplySensitive();
        this._cancelReviewButton.set_sensitive(false);
        this._mode.set_selected(0);
        this._reviewLabel.set_label('URL changed. Preview again to review this repository.');
        this._reviewStatus.set_label('');
    }

    _syncApplySensitive() {
        if (this._applyButton) this._applyButton.set_sensitive(!this._busy && this._review !== null && [1, 2].includes(this._mode.get_selected()));
    }

    _clearReview(message) {
        this._review = null;
        this._mode.set_selected(0);
        this._reviewLabel.set_label('Preview a repository to review its release identity.');
        this._reviewStatus.set_label(message);
        this._syncApplySensitive();
        this._cancelReviewButton.set_sensitive(false);
    }

    _forgetSourceReview(message) {
        this._sourceReview = null;
        this._sourceReviewDropdown = null;
        this._sourceReviewSnapshot = null;
        this._sourceReviewLabel.set_label(DEFAULT_SOURCE_REVIEW);
        this._sourceReviewStatus.set_label(message);
        this._syncSourceControls();
    }

    _clearSourceReview(message) {
        const dropdown = this._sourceReviewDropdown;
        this._forgetSourceReview(message);
        // Reset the row choice so the same action can be selected again for a fresh review.
        dropdown?.set_selected(0);
    }

    _syncSourceControls() {
        if (!this._sourceConfirm) return;
        const reviewed = this._sourceReview;
        this._sourceConfirm.set_sensitive(!this._busy && reviewed !== null && reviewed.restrictions.length === 0);
        this._sourceCancel.set_sensitive(!this._busy && reviewed !== null);
        for (const dropdown of this._dropdowns) dropdown.set_sensitive(!this._busy);
    }

    _setBusy(busy) {
        this._busy = busy;
        for (const widget of [this._retry, this._previewButton, this._url, this._mode]) widget.set_sensitive(!busy);
        this._syncApplySensitive();
        this._cancelReviewButton.set_sensitive(!busy && this._review !== null);
        this._cancelButton.set_sensitive(busy && !this._applying);
        this._syncSourceControls();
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
        // This is not a host-lifetime guarantee: forced or programmatic close can
        // still reach the host, so Rust state and doctor/list recovery remain authoritative.
        let restoreDeletable = null;
        if (mutating) {
            restoreDeletable = this._window.get_deletable();
            this._window.set_deletable(false);
        }
        if (kind === 'apply') this._reviewStatus.set_label('Installation in progress. Waiting for the result; do not close this window until it finishes.');
        this._setBusy(true);
        const cancellable = new Gio.Cancellable();
        this._cancellable = cancellable;
        this._operationKind = kind;
        try { await action(cancellable); }
        finally {
            this._applying = false;
            this._operationKind = null;
            if (restoreDeletable !== null) this._window.set_deletable(restoreDeletable);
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
            }
        }
    }

    _createSourceRow(row, selectedAction = null) {
        const item = new Adw.ActionRow({use_markup: false});
        item.set_title(row.uuid);
        item.set_subtitle(sourceDetail(row));
        item.set_title_lines(1);
        item.set_subtitle_lines(6);
        item.set_tooltip_text(sourceDetail(row));
        // The initial selection is set before the change handler is connected, so rebinding never previews.
        const selected = Math.max(0, SOURCE_ACTION_CHOICES.findIndex(choice => choice.action === selectedAction));
        const dropdown = new Gtk.DropDown({model: Gtk.StringList.new(SOURCE_ACTION_CHOICES.map(choice => choice.label)), selected, valign: Gtk.Align.CENTER, sensitive: !this._busy});
        item.add_suffix(dropdown);
        dropdown.connect('notify::selected', () => this._sourceChoiceChanged(row.uuid, dropdown));
        return {row: item, dropdown};
    }

    _sourceChoiceChanged(uuid, dropdown) {
        const choice = SOURCE_ACTION_CHOICES[dropdown.get_selected()];
        if (!choice?.action) {
            if (this._sourceReview?.uuid === uuid) this._clearSourceReview('Source review cleared. No source action was applied.');
            return;
        }
        this._previewSourceAction(uuid, choice.action, dropdown);
    }

    async _refresh() {
        await this._exclusive('refresh', async cancellable => {
            try {
                const rows = await readView(executablePath, 'sources', cancellable);
                if (this._closed || cancellable.is_cancelled()) return;
                // Keep a review only when its exact target still has the snapshot that was reviewed.
                const reviewed = this._sourceReview;
                const reviewedIndex = reviewed === null ? -1 : rows.findIndex(row => row.uuid === reviewed.uuid);
                const keepReview = reviewedIndex >= 0 && sourceSnapshot(rows[reviewedIndex]) === this._sourceReviewSnapshot;
                const replacements = rows.map((row, index) => this._createSourceRow(row, keepReview && index === reviewedIndex ? reviewed.action : null));
                for (const item of this._rows) this._group.remove(item);
                this._rows = replacements.map(item => item.row);
                this._dropdowns = replacements.map(item => item.dropdown);
                this._snapshots = new Map(rows.map(row => [row.uuid, sourceSnapshot(row)]));
                if (reviewed !== null) {
                    if (keepReview) this._sourceReviewDropdown = replacements[reviewedIndex].dropdown;
                    else this._forgetSourceReview('Source changed or is no longer tracked since review. Review the action again; nothing was applied.');
                }
                this._status.set_label(rows.length === 0 ? 'No tracked extensions.' : `${rows.length} tracked ${rows.length === 1 ? 'extension' : 'extensions'}`);
                for (const item of this._rows) this._group.add(item);
                this._syncSourceControls();
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) this._status.set_label(`Could not refresh tracked sources. ${plain(error.message ?? error)}`);
            }
        });
    }

    async _previewSourceAction(uuid, action, dropdown) {
        if (this._busy || this._closed) {
            dropdown.set_selected(0);
            return;
        }
        const snapshot = this._snapshots.get(uuid);
        if (snapshot === undefined) {
            dropdown.set_selected(0);
            this._sourceReviewStatus.set_label('This source is no longer tracked. Refresh sources before reviewing it.');
            return;
        }
        this._clearReview('');
        const previous = this._sourceReviewDropdown;
        this._forgetSourceReview('');
        if (previous && previous !== dropdown) previous.set_selected(0);
        this._sourceReviewLabel.set_label(`Checking ${SOURCE_ACTION_LABEL[action]} for ${uuid}…`);
        await this._exclusive('source-preview', async cancellable => {
            try {
                const preview = await previewSourceAction(executablePath, uuid, action, cancellable);
                if (this._closed || cancellable.is_cancelled()) return;
                this._sourceReview = preview;
                this._sourceReviewSnapshot = snapshot;
                this._sourceReviewDropdown = dropdown;
                this._sourceReviewLabel.set_label(sourceReviewText(preview));
                this._sourceReviewStatus.set_label(preview.restrictions.length > 0 ? 'Extstream restricts this action. Confirm is unavailable.' : 'Review the identity above, then confirm to apply exactly this action.');
                this._syncSourceControls();
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) {
                    this._sourceReview = null;
                    this._sourceReviewSnapshot = null;
                    this._sourceReviewLabel.set_label(DEFAULT_SOURCE_REVIEW);
                    this._sourceReviewStatus.set_label(`Source action preview refused or failed. No source was changed. ${plain(error.message ?? error)}`);
                    this._syncSourceControls();
                }
            }
        });
        if (!this._closed && this._sourceReview === null) dropdown.set_selected(0);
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
            this._sourceReviewStatus.set_label('Extstream restricts this action. Confirm is unavailable until the restriction is resolved.');
            return;
        }
        await this._exclusive('source-apply', async cancellable => {
            this._sourceReviewStatus.set_label('Source action in progress. Waiting for the result; do not close this window until it finishes.');
            try {
                const result = await applySourceAction(executablePath, reviewed, cancellable);
                if (this._closed) return;
                this._clearSourceReview(`${SOURCE_ACTION_DONE[result.action]} for ${result.uuid}. Refreshing sources.`);
                this._refreshQueued = true;
            } catch (error) {
                if (this._closed) return;
                this._clearSourceReview(`Could not confirm source action. Do not retry automatically. ${plain(error.message ?? error)}`);
                this._refreshQueued = true;
            }
        });
    }

    async _previewInstall() {
        let canonical;
        try { canonical = normalizeUrl(this._url.get_text()); }
        catch (error) { this._review = null; this._mode.set_selected(0); this._syncApplySensitive(); this._cancelReviewButton.set_sensitive(false); this._reviewLabel.set_label(plain(error.message)); this._reviewStatus.set_label(''); return; }
        this._url.set_text(canonical);
        await this._exclusive('preview', async cancellable => {
            this._clearSourceReview('');
            this._review = null;
            this._syncApplySensitive();
            this._mode.set_selected(0);
            this._reviewLabel.set_label('Checking repository and release…');
            this._reviewStatus.set_label('');
            try {
                const preview = await previewInstall(executablePath, canonical, cancellable);
                if (this._closed || cancellable.is_cancelled() || this._url.get_text() !== canonical) return;
                this._review = preview;
                const scope = preview.registered_only ? `Registered source; current mode: ${preview.existing_mode}.` : 'New source.';
                this._reviewLabel.set_label(`Repository: ${preview.repository_url}\nRepository ID: ${preview.repository_id}\nOwner ID: ${preview.owner_id}\nDisplay name: ${preview.display_name}\nUUID: ${preview.uuid}\nRelease: ${preview.release_tag} (ID ${preview.release_id})\nAsset: ${preview.asset_name} (ID ${preview.asset_id})\nPublished digest: ${preview.digest}\nGNOME major: ${preview.gnome_major}\n${scope}`);
                this._syncApplySensitive();
                this._cancelReviewButton.set_sensitive(true);
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) {
                    this._review = null;
                    this._mode.set_selected(0);
                    this._syncApplySensitive();
                    this._cancelReviewButton.set_sensitive(false);
                    this._reviewLabel.set_label('Preview refused or failed. No source was added.');
                    this._reviewStatus.set_label(`${plain(error.message ?? error)} For managed, unmanaged, or ambiguous local extensions, use extstream install for the guided ownership decision.`);
                }
            }
        });
    }

    async _applyInstall() {
        const reviewed = this._review;
        const selected = this._mode.get_selected();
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
                this._mode.set_selected(0);
                this._reviewLabel.set_label('Preview a repository to review its release identity.');
                this._reviewStatus.set_label(`Added ${result.uuid} at ${result.installed_tag} with ${result.mode} mode.`);
                this._syncApplySensitive();
                this._cancelReviewButton.set_sensitive(false);
                this._refreshQueued = true;
            } catch (error) {
                this._review = null;
                this._mode.set_selected(0);
                this._reviewLabel.set_label('Preview a repository to review its release identity.');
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
