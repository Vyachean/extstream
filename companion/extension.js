import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Main from 'resource:///org/gnome/shell/ui/main.js';
import {executablePath} from './config.js';
import {readView} from './client.js';

export default class ExtstreamExtension extends Extension {
    enable() {
        this._generation = (this._generation ?? 0) + 1;
        const generation = this._generation;
        this._closed = false;
        this._cancellable = null;
        this._notified = new Set();
        this._polling = false;
        this._poll();
        this._timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 60, () => {
            this._poll();
            return GLib.SOURCE_CONTINUE;
        });
    }

    disable() {
        this._generation++;
        this._closed = true;
        if (this._timer) GLib.Source.remove(this._timer);
        this._timer = 0;
        if (this._cancellable) this._cancellable.cancel();
        this._cancellable = null;
        this._polling = false;
        this._notified.clear();
    }

    async _poll() {
        if (this._closed || this._polling) return;
        this._polling = true;
        const generation = this._generation;
        const cancellable = new Gio.Cancellable();
        this._cancellable = cancellable;
        try {
            const pending = await readView(executablePath, 'pending', cancellable);
            if (this._closed || generation !== this._generation || cancellable.is_cancelled()) return;
            const sources = await readView(executablePath, 'sources', cancellable);
            if (this._closed || generation !== this._generation || cancellable.is_cancelled()) return;
            const known = new Map(sources.map(row => [row.uuid, row]));
            for (const item of pending) {
                const source = known.get(item.uuid);
                if (!source || source.state !== 'pending' || source.available_version !== item.version)
                    continue;
                const key = `${item.uuid}\u0000${item.version}`;
                if (this._notified.has(key)) continue;
                Main.extensionManager.notifyExtensionUpdate(item.uuid);
                this._notified.add(key);
            }
        } catch (error) {
            if (!this._closed && !cancellable.is_cancelled()) logError(error, 'Extstream pending poll failed');
        } finally {
            if (generation === this._generation) {
                if (this._cancellable === cancellable) this._cancellable = null;
                this._polling = false;
            }
        }
    }
}
