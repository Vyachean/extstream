// Compile-only composition with the GNOME 51 declarations; this file is never emitted or run.
import type Adw from 'gi://Adw';
import type Gtk from 'gi://Gtk';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import { PreferencesOperation } from '../../companion/preferences-operation.js';
import {
    PreferencesWindowLifecycle,
    type PreferencesWindowLifecyclePorts,
} from '../../companion/preferences-window-lifecycle.js';

/** @kniptypecheck Compile-only GNOME 51 type composition fixture. */
export function composeNativeWindowLifecycle(
    window: Gtk.Window,
    pages: readonly Adw.NavigationPage[],
    refresh: () => void,
    setBusy: (busy: boolean) => void,
    pop: () => void,
    dropReview: () => void,
    closeRefused: () => void,
    showApplyStatus: () => void,
): PreferencesWindowLifecycle<Gio.Cancellable> {
    const operation = new PreferencesOperation<Gio.Cancellable>();
    const ports: PreferencesWindowLifecyclePorts<Gio.Cancellable> = {
        createCancellable: () => new Gio.Cancellable(),
        isCurrent: () => true,
        onCloseRefused: closeRefused,
        onDropReview: dropReview,
        onPop: pop,
        onRefresh: refresh,
        onSetBusy: setBusy,
        onShowApplyStatus: showApplyStatus,
        pages,
        scheduler: {
            idle_add: (callback) => GLib.idle_add(GLib.PRIORITY_DEFAULT, callback),
            remove: (sourceId) => {
                GLib.Source.remove(sourceId);
            },
            timeout_add_seconds: (seconds, callback) =>
                GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, seconds, callback),
        },
        window,
    };
    return new PreferencesWindowLifecycle(operation, ports);
}
