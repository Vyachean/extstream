/// <reference types="@girs/gnome-shell/extensions/extension/ambient" />
/// <reference types="@girs/gnome-shell/ui/main/ambient" />
import { Extension } from 'resource:///org/gnome/shell/extensions/extension.js';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import { executablePath } from './config.js';
import { readView } from './client.js';
import { clearNotificationError, clearPollError, eligibleNotifications, shouldReportNotificationError, shouldReportPollError, } from './poll.js';
const POLL_INTERVAL_SECONDS = 60;
function errorForLogging(error) {
    if (error instanceof Error) {
        return error;
    }
    if (typeof error === 'object' && error !== null && 'message' in error) {
        const { message } = error;
        return new Error(typeof message === 'string' ? message : 'Unknown Shell polling error');
    }
    return new Error(typeof error === 'string' ? error : 'Unknown Shell polling error');
}
export default class ExtstreamExtension extends Extension {
    session = null;
    cancellable = null;
    polling = false;
    enable() {
        const session = {
            closed: false,
            idle: 0,
            reportedErrors: new Set(),
            timer: 0,
        };
        this.session = session;
        this.launchPoll(session);
        session.timer = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, POLL_INTERVAL_SECONDS, () => {
            if (this.session !== session || session.closed) {
                return GLib.SOURCE_REMOVE;
            }
            this.launchPoll(session);
            return GLib.SOURCE_CONTINUE;
        });
    }
    disable() {
        const { session } = this;
        if (session === null) {
            return;
        }
        session.closed = true;
        this.session = null;
        if (session.timer !== 0) {
            GLib.Source.remove(session.timer);
        }
        if (session.idle !== 0) {
            GLib.Source.remove(session.idle);
        }
        this.cancellable?.cancel();
    }
    launchPoll(session) {
        // This catch also handles cleanup and scheduling failures outside poll's try block.
        // oxlint-disable-next-line eslint/no-void -- void marks this fully handled promise as intentional fire-and-forget.
        void this.poll(session).catch((error) => {
            if (this.session === session && !session.closed) {
                logError(errorForLogging(error), 'Extstream pending poll failed');
            }
        });
    }
    isCurrent(session, cancellable) {
        return this.session === session && !session.closed && !cancellable.is_cancelled();
    }
    async poll(session) {
        if (this.session !== session || session.closed || this.polling || executablePath === null) {
            return;
        }
        this.polling = true;
        const cancellable = new Gio.Cancellable();
        this.cancellable = cancellable;
        let operation = 'read:pending';
        try {
            const pending = await readView(executablePath, 'pending', cancellable);
            if (!this.isCurrent(session, cancellable)) {
                return;
            }
            clearPollError(session.reportedErrors, 'read:pending');
            const pendingUuids = new Set(pending.map((item) => item.uuid));
            ExtstreamExtension.clearResolvedNotificationErrors(session.reportedErrors, pendingUuids);
            operation = 'read:sources';
            const sources = await readView(executablePath, 'sources', cancellable);
            if (!this.isCurrent(session, cancellable)) {
                return;
            }
            clearPollError(session.reportedErrors, 'read:sources');
            this.notifyPending(session, cancellable, pending, sources);
        }
        catch (error) {
            if (this.isCurrent(session, cancellable) &&
                shouldReportPollError(session.reportedErrors, error, operation)) {
                logError(errorForLogging(error), 'Extstream pending poll failed');
            }
        }
        finally {
            if (this.cancellable === cancellable) {
                this.cancellable = null;
            }
            this.polling = false;
            this.scheduleReplacementPoll(session);
        }
    }
    static clearResolvedNotificationErrors(reportedErrors, pendingUuids) {
        for (const operationKey of reportedErrors) {
            if (!operationKey.startsWith('notify:')) {
                continue;
            }
            const [, uuid] = operationKey.slice('notify:'.length).split(':', 1);
            if (uuid !== undefined && !pendingUuids.has(uuid)) {
                reportedErrors.delete(operationKey);
            }
        }
    }
    notifyPending(session, cancellable, pending, sources) {
        const eligible = eligibleNotifications(pending, sources, (uuid) => Main.extensionManager.lookup(uuid));
        for (const item of eligible) {
            if (!this.isCurrent(session, cancellable)) {
                return;
            }
            try {
                Main.extensionManager.notifyExtensionUpdate(item.uuid);
                clearNotificationError(session.reportedErrors, item.uuid);
            }
            catch (error) {
                if (this.isCurrent(session, cancellable) &&
                    shouldReportNotificationError(session.reportedErrors, item.uuid, error)) {
                    logError(errorForLogging(error), `Extstream could not notify update for ${item.uuid}`);
                }
            }
        }
    }
    scheduleReplacementPoll(finished) {
        const current = this.session;
        if (current === null || current.closed || current === finished || current.idle !== 0) {
            return;
        }
        current.idle = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
            current.idle = 0;
            if (this.session === current && !current.closed) {
                this.launchPoll(current);
            }
            return GLib.SOURCE_REMOVE;
        });
    }
}
