import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {executablePath} from './config.js';
import {readView} from './client.js';
import {clearNotificationError, clearPollError, eligibleNotifications, shouldReportNotificationError, shouldReportPollError} from './poll.js';

export default class ExtstreamExtension extends Extension {
    enable() {
        const session = {closed: false, timer: 0, idle: 0, reportedErrors: new Set()};
        this._session = session;
        this._poll(session);
        session.timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 60, () => {
            if (this._session !== session || session.closed) return GLib.SOURCE_REMOVE;
            this._poll(session);
            return GLib.SOURCE_CONTINUE;
        });
    }

    disable() {
        const session = this._session;
        if (!session) return;
        session.closed = true;
        this._session = null;
        if (session.timer) GLib.Source.remove(session.timer);
        if (session.idle) GLib.Source.remove(session.idle);
        this._cancellable?.cancel();
    }

    async _poll(session) {
        if (this._session !== session || session.closed || this._polling) return;
        this._polling = true;
        const cancellable = new Gio.Cancellable();
        this._cancellable = cancellable;
        let operation = 'read:pending';
        try {
            const pending = await readView(executablePath, 'pending', cancellable);
            if (this._session !== session || session.closed || cancellable.is_cancelled()) return;
            clearPollError(session.reportedErrors, 'read:pending');
            const pendingUuids = new Set(pending.map(item => item.uuid));
            for (const operationKey of session.reportedErrors) {
                if (operationKey.startsWith('notify:')) {
                    const uuid = operationKey.slice('notify:'.length).split(':', 1)[0];
                    if (!pendingUuids.has(uuid)) session.reportedErrors.delete(operationKey);
                }
            }
            operation = 'read:sources';
            const sources = await readView(executablePath, 'sources', cancellable);
            if (this._session !== session || session.closed || cancellable.is_cancelled()) return;
            clearPollError(session.reportedErrors, 'read:sources');
            for (const item of eligibleNotifications(pending, sources,
                uuid => Main.extensionManager.lookup(uuid))) {
                // Shell's native flag is authoritative and is set by the
                // notification call. It also deduplicates across re-enable.
                try {
                    if (this._session !== session || session.closed || cancellable.is_cancelled()) return;
                    Main.extensionManager.notifyExtensionUpdate(item.uuid);
                    clearNotificationError(session.reportedErrors, item.uuid);
                } catch (error) {
                    if (this._session === session && !session.closed && !cancellable.is_cancelled() &&
                        shouldReportNotificationError(session.reportedErrors, item.uuid, error))
                        logError(error, `Extstream could not notify update for ${item.uuid}`);
                }
            }
        } catch (error) {
            if (this._session === session && !session.closed && !cancellable.is_cancelled()) {
                if (shouldReportPollError(session.reportedErrors, error, operation))
                    logError(error, 'Extstream pending poll failed');
            }
        } finally {
            if (this._cancellable === cancellable) this._cancellable = null;
            this._polling = false;
            // A new enable may have tried to poll while the cancelled prior
            // invocation was unwinding. Schedule exactly one immediate retry.
            const current = this._session;
            if (current && !current.closed && current !== session && !current.idle) {
                current.idle = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
                    current.idle = 0;
                    if (this._session === current && !current.closed) this._poll(current);
                    return GLib.SOURCE_REMOVE;
                });
            }
        }
    }
}
