// On-demand GNOME application action; no persistent daemon or Shell extension.
// All authorization, network activity and delivery are in the Rust CLI.
const Gio = imports.gi.Gio;
const GLib = imports.gi.GLib;
const app = new Gio.Application({
    application_id: 'io.github.Vyachean.Extstream',
    flags: Gio.ApplicationFlags.IS_SERVICE,
    inactivity_timeout: 1000,
});
const executable = ARGV[0];
const update = new Gio.SimpleAction({
    name: 'update',
    parameter_type: new GLib.VariantType('s'),
});

function result(title, body) {
    const notification = new Gio.Notification();
    notification.set_title(title);
    notification.set_body(body);
    app.send_notification('delivery-result', notification);
}

update.connect('activate', (_action, parameter) => {
    const token = parameter.deep_unpack();
    if (typeof token !== 'string' || !/^sha256:[0-9a-f]{64}$/.test(token)) {
        printerr('Extstream: invalid notification action ignored');
        return;
    }
    // Do not log the action token, child arguments or environment.
    printerr('Extstream: valid notification action received');
    app.hold();
    try {
        const child = Gio.Subprocess.new(
            ['/usr/bin/timeout', '--kill-after=5s', '25m', executable,
                'notification-update', token],
            Gio.SubprocessFlags.NONE);
        printerr('Extstream: notification update child started');
        child.wait_check_async(null, (process, asyncResult) => {
            try {
                process.wait_check_finish(asyncResult);
                result('Extension update delivered', 'GNOME will apply the pending update.');
            } catch (error) {
                printerr('Extstream: notification update child failed: ' +
                    String(error.message).replaceAll(token, '[redacted]'));
                result('Extension update needs attention',
                    'Delivery may be incomplete or already queued. Run extstream list, then extstream doctor with the extension UUID before retrying.');
            } finally {
                app.release();
            }
        });
    } catch (error) {
        try {
            printerr('Extstream: notification update launch failed: ' +
                String(error.message).replaceAll(token, '[redacted]'));
            result('Extension update not delivered', 'Extstream could not start the update.');
        } finally {
            app.release();
        }
    }
});
app.add_action(update);
app.run(['extstream-notification']);
