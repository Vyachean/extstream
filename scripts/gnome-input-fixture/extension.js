/* Test-only GNOME Shell fixture. This directory is never part of companion.zip. */
import Gio from 'gi://Gio';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const BUS_NAME = 'org.vyachean.Extstream.CiInputFixture';
const OBJECT_PATH = '/org/vyachean/Extstream/CiInputFixture';
const XML = `<node>
  <interface name="org.vyachean.Extstream.CiInputFixture">
    <method name="FocusWindow">
      <arg type="s" direction="in"/><arg type="u" direction="in"/>
      <arg type="b" direction="out"/>
      <arg type="i" direction="out"/><arg type="i" direction="out"/>
      <arg type="i" direction="out"/><arg type="i" direction="out"/>
      <arg type="i" direction="out"/><arg type="i" direction="out"/>
    </method>
    <method name="InspectWindow">
      <arg type="s" direction="in"/><arg type="u" direction="in"/>
      <arg type="b" direction="out"/>
      <arg type="i" direction="out"/><arg type="i" direction="out"/>
      <arg type="i" direction="out"/><arg type="i" direction="out"/>
      <arg type="i" direction="out"/><arg type="i" direction="out"/>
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
    if (value.x < 0 || value.y < 0 || value.width <= 0 || value.height <= 0 ||
        value.width > 16384 || value.height > 16384)
        throw new Error('compositor returned invalid window geometry');
    return value;
}

function describe(window, focused) {
    const geometry = rect(window);
    const [pointerX, pointerY] = global.get_pointer();
    return [focused, geometry.x, geometry.y, geometry.width, geometry.height,
        Math.trunc(pointerX), Math.trunc(pointerY)];
}

export default class CiInputFixture extends Extension {
    enable() {
        this._connection = Gio.bus_get_sync(Gio.BusType.SESSION, null);
        this._exported = Gio.DBusExportedObject.wrapJSObject(XML, {
            FocusWindow(title, pid) {
                const window = matchWindow(title, pid);
                window.activate(global.get_current_time());
                return describe(window, global.display.focus_window === window);
            },
            InspectWindow(title, pid) {
                const window = matchWindow(title, pid);
                return describe(window, global.display.focus_window === window);
            },
        });
        this._exported.export(this._connection, OBJECT_PATH);
        this._ownerId = Gio.bus_own_name_on_connection(this._connection, BUS_NAME,
            Gio.BusNameOwnerFlags.DO_NOT_QUEUE, null, null);
    }

    disable() {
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
