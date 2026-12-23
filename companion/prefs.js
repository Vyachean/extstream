import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import {executablePath} from './config.js';
import {readView} from './client.js';

function detail(row) {
    const escape = item => GLib.markup_escape_text(String(item), -1);
    const value = item => item === null ? 'Unknown' : escape(item);
    return `URL: ${escape(row.url)}\nMode: ${escape(row.mode)}\nInstalled version: ${value(row.installed_version)}\nAvailable version: ${value(row.available_version)}\nState: ${escape(row.state)}`;
}

function plainDetail(row) {
    const value = item => item === null ? 'Unknown' : String(item);
    return `UUID: ${row.uuid}\nURL: ${row.url}\nMode: ${row.mode}\nInstalled version: ${value(row.installed_version)}\nAvailable version: ${value(row.available_version)}\nState: ${row.state}`;
}

export default class ExtstreamPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        window.set_title('Extstream');
        window.set_default_size(620, 520);
        this._window = window;
        this._page = new Adw.PreferencesPage({title: 'Tracked extensions', icon_name: 'view-list-symbolic'});
        this._group = new Adw.PreferencesGroup({title: 'Sources', description: 'Read-only status from the Extstream command line.'});
        this._rows = [];
        this._status = new Gtk.Label({label: 'Loading tracked sources…', xalign: 0, wrap: true, selectable: true, use_markup: false});
        this._status.set_margin_top(8);
        this._status.set_margin_bottom(8);
        this._retry = new Gtk.Button({label: 'Refresh', halign: Gtk.Align.START, tooltip_text: 'Refresh tracked source status'});
        this._retry.connect('clicked', () => this._refresh());
        this._group.add(this._status);
        this._group.add(this._retry);
        this._page.add(this._group);
        window.add(this._page);
        this._closed = false;
        this._busy = false;
        this._cancellable = null;
        this._refresh();
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 30, () => {
            this._refresh();
            return GLib.SOURCE_CONTINUE;
        });
        window.connect('close-request', () => {
            this._closed = true;
            if (this._timer) GLib.Source.remove(this._timer);
            this._timer = 0;
            if (this._cancellable) this._cancellable.cancel();
            return false;
        });
    }

    async _refresh() {
        if (this._busy || this._closed) return;
        this._busy = true;
        const cancellable = new Gio.Cancellable();
        this._cancellable = cancellable;
        this._retry.set_sensitive(false);
        try {
            const rows = await readView(executablePath, 'sources', cancellable);
            if (this._closed) return;
            const replacements = rows.map(row => {
                const item = new Adw.ActionRow({title: GLib.markup_escape_text(row.uuid, -1), subtitle: detail(row)});
                item.set_title_lines(1);
                item.set_subtitle_lines(6);
                item.set_tooltip_text(plainDetail(row));
                return item;
            });
            for (const item of this._rows) this._group.remove(item);
            this._rows = replacements;
            if (rows.length === 0) {
                this._status.set_label('No tracked extensions.');
            } else {
                this._status.set_label(`${rows.length} tracked ${rows.length === 1 ? 'extension' : 'extensions'}`);
            }
            for (const item of replacements) this._group.add(item);
        } catch (error) {
            if (!this._closed) this._status.set_label(`Could not refresh tracked sources. ${String(error.message ?? error)}`);
        } finally {
            this._busy = false;
            if (this._cancellable === cancellable) this._cancellable = null;
            if (!this._closed) this._retry.set_sensitive(true);
        }
    }
}
