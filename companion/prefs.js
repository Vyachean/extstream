import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import {executablePath} from './config.js';
import {readView} from './client.js';

const REFRESH_MS = 30_000;

function detail(row) {
    const value = item => item === null ? 'Unknown' : item;
    return `URL: ${row.url}\nMode: ${row.mode}\nInstalled version: ${value(row.installed_version)}\nAvailable version: ${value(row.available_version)}\nState: ${row.state}`;
}

export default class ExtstreamPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        window.set_title('Extstream');
        window.set_default_size(620, 520);
        this._window = window;
        this._page = new Adw.PreferencesPage({title: 'Tracked extensions', icon_name: 'view-list-symbolic'});
        this._group = new Adw.PreferencesGroup({title: 'Sources', description: 'Read-only status from the Extstream command line.'});
        this._status = new Gtk.Label({label: 'Loading tracked sources…', xalign: 0, wrap: true, selectable: true});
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
        this._cancellable = new Gio.Cancellable();
        this._refresh();
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, REFRESH_MS / 1000, () => {
            this._refresh();
            return this._closed ? GLib.SOURCE_REMOVE : GLib.SOURCE_CONTINUE;
        });
        window.connect('close-request', () => {
            this._closed = true;
            this._cancellable.cancel();
            if (this._timer) GLib.Source.remove(this._timer);
            return false;
        });
    }

    async _refresh() {
        if (this._busy || this._closed) return;
        this._busy = true;
        this._retry.set_sensitive(false);
        try {
            const rows = await readView(executablePath, 'sources', this._cancellable);
            if (this._closed) return;
            for (const child of this._group.get_children()) {
                if (child !== this._status && child !== this._retry) this._group.remove(child);
            }
            if (rows.length === 0) {
                this._status.set_label('No tracked extensions.');
            } else {
                this._status.set_label(`${rows.length} tracked ${rows.length === 1 ? 'extension' : 'extensions'}`);
                for (const row of rows) {
                    const item = new Adw.ActionRow({title: row.uuid, subtitle: detail(row)});
                    item.set_title_lines(1);
                    item.set_subtitle_lines(6);
                    item.set_tooltip_text(detail(row));
                    this._group.add(item);
                }
            }
        } catch (error) {
            if (!this._closed) this._status.set_label(`Could not refresh tracked sources. ${error.message}`);
        } finally {
            this._busy = false;
            if (!this._closed) this._retry.set_sensitive(true);
        }
    }
}
