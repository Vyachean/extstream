/* Test-only GNOME Shell fixture. This directory is never part of companion.zip. */
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Clutter from 'gi://Clutter';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const BUS_NAME = 'org.vyachean.Extstream.CiInputFixture';
const OBJECT_PATH = '/org/vyachean/Extstream/CiInputFixture';
const XML = `<node>
  <interface name="org.vyachean.Extstream.CiInputFixture">
    <method name="ListWindows">
      <arg type="a(suiiii)" direction="out"/>
    </method>
    <method name="FocusWindow">
      <arg type="s" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="b" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
    </method>
    <method name="InspectWindow">
      <arg type="s" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="b" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
    </method>
    <method name="MovePointer">
      <arg type="s" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="b" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
    </method>
    <method name="ClickPrimary">
      <arg type="s" direction="in"/>
      <arg type="u" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="i" direction="in"/>
      <arg type="b" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
      <arg type="i" direction="out"/>
    </method>
  </interface>
</node>`;

function matchWindow(title, pid) {
    if (typeof title !== 'string' || title.length < 1 || title.length > 180 ||
        !Number.isInteger(pid) || pid <= 1 || pid > 0x7fffffff)
        throw new Error('invalid bounded title or PID');
    const matches = global.get_window_actors().map(actor => actor.meta_window)
        .filter(window => window && window.get_title() === title && window.get_pid() === pid);
    if (matches.length !== 1)
        throw new Error(`expected one compositor window for title/PID; found ${matches.length}`);
    return matches[0];
}

function rect(window) {
    const value = window.get_frame_rect();
    if (value.x < 0 || value.y < 0 || value.x > 16384 || value.y > 16384 ||
        value.width <= 0 || value.height <= 0 ||
        value.width > 16384 || value.height > 16384)
        throw new Error('compositor returned invalid window geometry');
    return value;
}

function describe(window, focused) {
    const frame = rect(window);
    if (typeof window.get_buffer_rect !== 'function')
        throw new Error('compositor window has no get_buffer_rect method');
    const buffer = window.get_buffer_rect();
    if (buffer.x < 0 || buffer.y < 0 || buffer.x > 16384 || buffer.y > 16384 ||
        buffer.width <= 0 || buffer.height <= 0 ||
        buffer.width > 16384 || buffer.height > 16384)
        throw new Error('compositor returned invalid buffer geometry');
    const [pointerX, pointerY] = global.get_pointer();
    return [focused, frame.x, frame.y, frame.width, frame.height,
        buffer.x, buffer.y, buffer.width, buffer.height,
        Math.trunc(pointerX), Math.trunc(pointerY)];
}

function validateTarget(window, x, y, width, height) {
    const geometry = rect(window);
    if (![x, y, width, height].every(Number.isInteger) || width <= 0 || height <= 0 ||
        x < geometry.x || y < geometry.y || x + width > geometry.x + geometry.width ||
        y + height > geometry.y + geometry.height)
        throw new Error('pointer target is outside the exact foreground window');
    const onMonitor = Main.layoutManager.monitors.some(monitor =>
        x >= monitor.x && y >= monitor.y && x + width <= monitor.x + monitor.width &&
        y + height <= monitor.y + monitor.height);
    if (!onMonitor)
        throw new Error('pointer target is outside every active monitor');
}

function requireFocused(title, pid, x, y, width, height) {
    const window = matchWindow(title, pid);
    if (global.display.focus_window !== window)
        throw new Error('exact title/PID window is not foreground');
    validateTarget(window, x, y, width, height);
    return window;
}

export default class CiInputFixture extends Extension {
    enable() {
        this._pointer = null;
        this._releaseSource = 0;
        this._connection = null;
        this._exported = null;
        this._ownerId = 0;
        try {
            const context = global.stage?.context;
            if (!context || typeof context.get_backend !== 'function')
                throw new Error('Clutter stage context has no get_backend method');
            const backend = context.get_backend();
            if (!backend || typeof backend.get_default_seat !== 'function')
                throw new Error('Clutter backend has no get_default_seat method');
            const seat = backend.get_default_seat();
            if (!seat || typeof seat.create_virtual_device !== 'function')
                throw new Error('Clutter seat has no create_virtual_device method');
            if (!Clutter.InputDeviceType || Clutter.InputDeviceType.POINTER_DEVICE === undefined)
                throw new Error('Clutter POINTER_DEVICE enum is unavailable');
            if (!Clutter.ButtonState || Clutter.ButtonState.PRESSED === undefined ||
                Clutter.ButtonState.RELEASED === undefined)
                throw new Error('Clutter button state enum is unavailable');
            this._pointer = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
            if (!this._pointer || typeof this._pointer.notify_absolute_motion !== 'function' ||
                typeof this._pointer.notify_button !== 'function' ||
                typeof this._pointer.run_dispose !== 'function')
                throw new Error('Clutter virtual pointer methods are unavailable');

            const extension = this;
            this._connection = Gio.bus_get_sync(Gio.BusType.SESSION, null);
            this._exported = Gio.DBusExportedObject.wrapJSObject(XML, {
                ListWindows() {
                    return [global.get_window_actors().map(actor => actor.meta_window)
                        .filter(window => window && window.get_title() && window.get_pid() > 1)
                        .slice(0, 80).map(window => {
                            const frame = rect(window);
                            return [window.get_title().slice(0, 180), window.get_pid(),
                                frame.x, frame.y, frame.width, frame.height];
                        })];
                },
                FocusWindow(title, pid) {
                    const window = matchWindow(title, pid);
                    window.activate(global.get_current_time());
                    return describe(window, global.display.focus_window === window);
                },
                InspectWindow(title, pid) {
                    const window = matchWindow(title, pid);
                    return describe(window, global.display.focus_window === window);
                },
                MovePointer(title, pid, x, y, width, height) {
                    const window = requireFocused(title, pid, x, y, width, height);
                    extension._pointer.notify_absolute_motion(GLib.get_monotonic_time(), x + Math.trunc(width / 2), y + Math.trunc(height / 2));
                    return describe(window, global.display.focus_window === window);
                },
                ClickPrimary(title, pid, x, y, width, height) {
                    const window = requireFocused(title, pid, x, y, width, height);
                    x += Math.trunc(width / 2);
                    y += Math.trunc(height / 2);
                    const [pointerX, pointerY] = global.get_pointer();
                    if (Math.trunc(pointerX) !== x || Math.trunc(pointerY) !== y)
                        throw new Error(`pointer is not at requested verified target: ${pointerX},${pointerY}`);
                    if (extension._releaseSource)
                        throw new Error('primary button release is already pending');
                    extension._pointer.notify_button(GLib.get_monotonic_time(), 1, Clutter.ButtonState.PRESSED);
                    extension._releaseSource = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 80, () => {
                        extension._pointer.notify_button(GLib.get_monotonic_time(), 1, Clutter.ButtonState.RELEASED);
                        extension._releaseSource = 0;
                        return GLib.SOURCE_REMOVE;
                    });
                    return describe(window, global.display.focus_window === window);
                },
            });
            this._exported.export(this._connection, OBJECT_PATH);
            this._ownerId = Gio.bus_own_name_on_connection(this._connection, BUS_NAME,
                Gio.BusNameOwnerFlags.DO_NOT_QUEUE, null, null);
        } catch (error) {
            this._cleanupPointer();
            this._connection = null;
            this._exported = null;
            throw error;
        }
    }

    _cleanupPointer() {
        if (this._releaseSource) {
            GLib.source_remove(this._releaseSource);
            this._releaseSource = 0;
            if (this._pointer && typeof this._pointer.notify_button === 'function')
                this._pointer.notify_button(GLib.get_monotonic_time(), 1, Clutter.ButtonState.RELEASED);
        }
        const pointer = this._pointer;
        this._pointer = null;
        if (pointer && typeof pointer.run_dispose === 'function')
            pointer.run_dispose();
    }

    disable() {
        this._cleanupPointer();
        if (this._ownerId) {
            Gio.bus_unown_name(this._ownerId);
            this._ownerId = 0;
        }
        if (this._exported) {
            this._exported.unexport();
            this._exported = null;
        }
        this._connection = null;
    }
}
