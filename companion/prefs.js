import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import {executablePath} from './config.js';
import {applyInstall, previewInstall, readView} from './client.js';

function plain(value) { return String(value); }
function normalizeUrl(value) {
    const input = value.trim();
    const match = /^https:\/\/github\.com\/([^/?#]+)\/([^/?#]+)\/?$/i.exec(input);
    if (!match) throw new Error('Enter a GitHub repository URL such as https://github.com/owner/repository.');
    return `https://github.com/${match[1].toLowerCase()}/${match[2].toLowerCase()}`;
}
function sourceDetail(row) {
    const value = item => item === null ? 'Unknown' : plain(item);
    return `URL: ${row.url}\nMode: ${row.mode}\nInstalled version: ${value(row.installed_version)}\nAvailable version: ${value(row.available_version)}\nState: ${row.state}`;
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
        this._rows = [];
        this._refreshQueued = false;
        this._refreshIdle = 0;

        this._page = new Adw.PreferencesPage({title: 'Tracked extensions', icon_name: 'view-list-symbolic'});
        this._group = new Adw.PreferencesGroup({title: 'Sources', description: 'Source state is read from the Extstream command line.'});
        this._status = new Gtk.Label({label: 'Loading tracked sources…', xalign: 0, wrap: true, selectable: true});
        this._status.set_margin_top(8);
        this._status.set_margin_bottom(8);
        this._retry = new Gtk.Button({label: 'Refresh', halign: Gtk.Align.START});
        this._retry.connect('clicked', () => this._refresh());
        this._cancelButton = new Gtk.Button({label: 'Cancel current read or preview', halign: Gtk.Align.START, sensitive: false});
        this._cancelButton.connect('clicked', () => {
            this._cancellable?.cancel();
            if (this._operationKind === 'preview') this._reviewLabel.set_label('Preview cancelled. No source was added.');
            else if (this._operationKind === 'refresh') this._status.set_label('Refresh cancelled. Existing source rows are unchanged.');
        });
        this._group.add(this._status);
        this._group.add(this._retry);
        this._group.add(this._cancelButton);

        this._addGroup = new Adw.PreferencesGroup({title: 'Add source', description: 'Preview the exact release before choosing how updates may be delivered.'});
        this._url = new Gtk.Entry({placeholder_text: 'https://github.com/owner/repository', hexpand: true, activates_default: false});
        this._url.connect('changed', () => this._invalidateReview());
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
        this._page.add(this._addGroup);
        this._page.add(this._group);
        window.add(this._page);

        this._refresh();
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 30, () => {
            this._refresh();
            return this._closed ? GLib.SOURCE_REMOVE : GLib.SOURCE_CONTINUE;
        });
        window.connect('close-request', () => {
            if (this._applying) {
                this._status.set_label('Installation is still running. Wait for its result before closing this window.');
                return true;
            }
            this._closed = true;
            if (this._timer) GLib.Source.remove(this._timer);
            this._timer = 0;
            if (this._refreshIdle) GLib.Source.remove(this._refreshIdle);
            this._refreshIdle = 0;
            this._refreshQueued = false;
            this._review = null;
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

    _setBusy(busy) {
        this._busy = busy;
        for (const widget of [this._retry, this._previewButton, this._url, this._mode]) widget.set_sensitive(!busy);
        this._syncApplySensitive();
        this._cancelReviewButton.set_sensitive(!busy && this._review !== null);
        this._cancelButton.set_sensitive(busy && !this._applying);
    }

    async _exclusive(kind, action) {
        if (this._closed) return;
        if (this._busy) {
            if (kind === 'refresh') this._refreshQueued = true;
            return;
        }
        this._applying = kind === 'apply';
        // Disable the ordinary native close affordance before a mutation starts.
        // This is not a host-lifetime guarantee: forced or programmatic close can
        // still reach the host, so Rust state and doctor/list recovery remain authoritative.
        let restoreDeletable = null;
        if (this._applying) {
            restoreDeletable = this._window.get_deletable();
            this._window.set_deletable(false);
            this._reviewStatus.set_label('Installation in progress. Waiting for the result; do not close this window until it finishes.');
        }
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

    async _refresh() {
        await this._exclusive('refresh', async cancellable => {
            try {
                const rows = await readView(executablePath, 'sources', cancellable);
                if (this._closed || cancellable.is_cancelled()) return;
                const replacements = rows.map(row => {
                    const item = new Adw.ActionRow({title: row.uuid, subtitle: sourceDetail(row), use_markup: false});
                    item.set_title_lines(1);
                    item.set_subtitle_lines(6);
                    item.set_tooltip_text(sourceDetail(row));
                    return item;
                });
                for (const item of this._rows) this._group.remove(item);
                this._rows = replacements;
                this._status.set_label(rows.length === 0 ? 'No tracked extensions.' : `${rows.length} tracked ${rows.length === 1 ? 'extension' : 'extensions'}`);
                for (const item of replacements) this._group.add(item);
            } catch (error) {
                if (!this._closed && !cancellable.is_cancelled()) this._status.set_label(`Could not refresh tracked sources. ${plain(error.message ?? error)}`);
            }
        });
    }

    async _previewInstall() {
        let canonical;
        try { canonical = normalizeUrl(this._url.get_text()); }
        catch (error) { this._review = null; this._mode.set_selected(0); this._syncApplySensitive(); this._cancelReviewButton.set_sensitive(false); this._reviewLabel.set_label(plain(error.message)); this._reviewStatus.set_label(''); return; }
        this._url.set_text(canonical);
        await this._exclusive('preview', async cancellable => {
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
