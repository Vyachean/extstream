import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {executablePath} from './config.js';
import {readView} from './client.js';

export default class ExtstreamExtension extends Extension {
    enable() {
        this._generation = (this._generation ?? 0) + 1;
        const generation = this._generation;
        this._closed = false;
        this._notified ??= new Set();
        this._notifiedLimit = 256;
        this._polling ??= false;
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
                const extension = Main.extensionManager.lookup(item.uuid);
                if (!extension || extension.hasUpdate) continue;
                const key = `${item.uuid}\u0000${item.version}`;
                if (this._notified.has(key) || this._notified.size >= this._notifiedLimit) continue;
                try {
                    Main.extensionManager.notifyExtensionUpdate(item.uuid);
                    this._notified.add(key);
                } catch (error) {
                    logError(error, `Extstream could not notify update for ${item.uuid}`);
                }
            }
        } catch (error) {
            if (!this._closed && !cancellable.is_cancelled()) logError(error, 'Extstream pending poll failed');
        } finally {
            if (this._cancellable === cancellable) {
                this._cancellable = null;
                this._polling = false;
                if (!this._closed && generation !== this._generation)
                    GLib.idle_add(GLib.PRIORITY_DEFAULT, () => { this._poll(); return GLib.SOURCE_REMOVE; });
            }
        }
    }
}
