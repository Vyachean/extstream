import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import System from 'system';
import ExtstreamPreferencesUI from './preferences-ui.js';
import {setReviewWindowFactory, installLinkApplication, parseInstallUri} from './install-link.js';

function sleep(milliseconds) {
    return new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, milliseconds, () => {
        resolve();
        return GLib.SOURCE_REMOVE;
    }));
}

async function captureWindow(window, name, directory, review) {
    await sleep(200);
    const width = window.get_width();
    const height = window.get_height();
    if (!window.get_mapped() || width <= 0 || height <= 0)
        throw new Error(`Standalone link window was not mapped for ${name} capture.`);
    const snapshot = new Gtk.Snapshot();
    Gtk.WidgetPaintable.new(window).snapshot(snapshot, width, height);
    const node = snapshot.to_node();
    if (node === null)
        throw new Error(`GTK produced no render node for ${name} capture.`);
    const texture = window.get_native().get_renderer().render_texture(node, null);
    const path = GLib.build_filenamev([directory, `${name}.png`]);
    if (texture === null || !texture.save_to_png(path))
        throw new Error(`Could not save the ${name} standalone link screenshot.`);
    const [ok, bytes] = Gio.File.new_for_path(path).load_contents(null);
    if (!ok)
        throw new Error(`Could not read the ${name} standalone link screenshot.`);
    GLib.file_set_contents(GLib.build_filenamev([directory, `${name}.json`]),
        JSON.stringify({name, width, height, dark: Adw.StyleManager.get_default().get_dark(),
            repository_url: review.repository_url, uuid: review.uuid, release_tag: review.release_tag,
            review_visible: true, sha256: GLib.compute_checksum_for_data(GLib.ChecksumType.SHA256, bytes)}) + '\n');
}

async function captureLinkVariants(window, directory, review) {
    const style = Adw.StyleManager.get_default();
    const originalScheme = style.get_color_scheme();
    const directoryFile = Gio.File.new_for_path(directory);
    directoryFile.make_directory_with_parents(null);
    try {
        style.set_color_scheme(Adw.ColorScheme.FORCE_LIGHT);
        window.set_default_size(620, 680);
        await captureWindow(window, 'standalone-link-compact', directory, review);
        window.set_default_size(430, 680);
        for (let attempt = 0; attempt < 30 && window.get_width() > 450; attempt++)
            await sleep(100);
        if (window.get_width() > 450)
            throw new Error(`Standalone link window did not narrow; width=${window.get_width()}.`);
        await captureWindow(window, 'standalone-link-narrow', directory, review);
        style.set_color_scheme(Adw.ColorScheme.FORCE_DARK);
        for (let attempt = 0; attempt < 30 && !style.get_dark(); attempt++)
            await sleep(100);
        if (!style.get_dark())
            throw new Error('Standalone link window did not apply the dark GTK theme.');
        await captureWindow(window, 'standalone-link-dark', directory, review);
    } finally {
        style.set_color_scheme(originalScheme);
    }
}

function createReviewWindow(app, repositoryUrl) {
    const window = new Adw.PreferencesWindow({title: 'Extstream', default_width: 620, default_height: 680});
    app.add_window(window);
    const preferences = new ExtstreamPreferencesUI();
    preferences.fillPreferencesWindow(window);
    preferences.openInstallReview(repositoryUrl);
    window.connect('map', () => {
        print('EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED');
    });
    return {
        window,
        present: () => window.present(),
        captureReview: async () => {
            if (preferences._review === null) {
                preferences._previewButton.emit('clicked');
                for (let attempt = 0; attempt < 200 && preferences._review === null && preferences._busy; attempt++)
                    await sleep(25);
            }
            if (preferences._review === null)
                throw new Error(`Standalone link review preview did not complete: ${preferences._reviewStatus.get_label()}`);
            await captureLinkVariants(window, GLib.getenv('EXTSTREAM_LINK_CAPTURE_DIR'), preferences._review);
            print('EXTSTREAM_INSTALL_LINK_REVIEW_CAPTURE_COMPLETE');
        },
        showInstallLinkRefusal: message => preferences.showInstallLinkRefusal(message),
        testApplyNotify: async () => {
            preferences._previewButton.emit('clicked');
            for (let attempt = 0; attempt < 200 && preferences._review === null && preferences._busy; attempt++)
                await sleep(25);
            if (preferences._review === null) throw new Error('Test review preview did not complete.');
            preferences._notifyChoice.set_active(true);
            preferences._applyButton.emit('clicked');
            for (let attempt = 0; attempt < 400 && preferences._busy; attempt++)
                await sleep(25);
            if (preferences._busy || preferences._review !== null ||
                !preferences._reviewStatus.get_label().includes('Added '))
                throw new Error(`Test install did not complete successfully: ${preferences._reviewStatus.get_label()}`);
            print('EXTSTREAM_INSTALL_LINK_APPLY_COMPLETE');
        },
        testCancelReview: async () => {
            preferences._previewButton.emit('clicked');
            for (let attempt = 0; attempt < 200 && preferences._review === null && preferences._busy; attempt++)
                await sleep(25);
            if (preferences._review === null) throw new Error('Test review preview did not complete.');
            preferences._cancelReviewButton.emit('clicked');
            print('EXTSTREAM_INSTALL_LINK_REVIEW_CANCELLED');
        },
    };
}

function createErrorWindow(app, message) {
    const window = new Adw.ApplicationWindow({application: app, title: 'Extstream link', default_width: 420, default_height: 180});
    const box = new Gtk.Box({orientation: Gtk.Orientation.VERTICAL, spacing: 12, margin_top: 24, margin_bottom: 24, margin_start: 24, margin_end: 24});
    box.append(new Gtk.Label({label: 'This link could not be opened safely.', xalign: 0, wrap: true}));
    box.append(new Gtk.Label({label: message, xalign: 0, wrap: true, selectable: true}));
    window.set_content(box);
    return {window, present: () => window.present(), showInstallLinkRefusal: () => {}};
}

setReviewWindowFactory(createReviewWindow, createErrorWindow);
// Validate the raw launcher argument before GApplication turns it into a GFile.
if (ARGV.length !== 1) {
    print('Extstream link launcher requires exactly one URI argument.');
    System.exit(2);
}
try {
    parseInstallUri(ARGV[0]);
} catch (error) {
    print(String(error.message ?? error));
    System.exit(2);
}
// GApplication.run() takes argv including argv[0], while GJS exposes user
// arguments only in ARGV. Passing ARGV directly treats the first URI as the
// executable name, so the open signal is never emitted for gio open.
installLinkApplication().run([System.programInvocationName, ...ARGV]);
