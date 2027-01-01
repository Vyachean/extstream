// Test-only GJS driver. It composes the shipped app and preferences controller,
// while keeping automation actions and capture code out of companion.zip.
import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import System from 'system';
import ExtstreamPreferencesUI from './preferences-ui.js';
import {installLinkApplication, parseInstallUri} from './install-link.js';

function sleep(ms) {
    return new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
        resolve(); return GLib.SOURCE_REMOVE;
    }));
}
async function waitForPreview(preferences) {
    preferences._addView.previewButton.emit('clicked');
    for (let i = 0; i < 200 && preferences._review === null && preferences._busy; i++) await sleep(25);
    if (preferences._review === null) throw new Error(`Preview failed: ${preferences._addView.reviewStatus.get_label()}`);
}
async function capture(window, name, directory, review) {
    await sleep(200);
    const width = window.get_width(), height = window.get_height();
    if (!window.get_mapped() || width <= 0 || height <= 0) throw new Error(`Window was not mapped for ${name}.`);
    const snapshot = new Gtk.Snapshot();
    Gtk.WidgetPaintable.new(window).snapshot(snapshot, width, height);
    const node = snapshot.to_node();
    if (node === null) throw new Error(`GTK produced no render node for ${name}.`);
    const texture = window.get_native().get_renderer().render_texture(node, null);
    const path = GLib.build_filenamev([directory, `${name}.png`]);
    if (texture === null || !texture.save_to_png(path)) throw new Error(`Could not save ${name}.`);
    const [ok, bytes] = Gio.File.new_for_path(path).load_contents(null);
    if (!ok) throw new Error(`Could not read ${name}.`);
    const manifest = {name, width, height, dark: Adw.StyleManager.get_default().get_dark(),
        repository_url: review.repository_url, uuid: review.uuid, release_tag: review.release_tag,
        review_visible: true, sha256: GLib.compute_checksum_for_data(GLib.ChecksumType.SHA256, bytes)};
    GLib.file_set_contents(GLib.build_filenamev([directory, `${name}.json`]), JSON.stringify(manifest) + '\n');
}
async function captureVariants(window, directory, review) {
    Gio.File.new_for_path(directory).make_directory_with_parents(null);
    const style = Adw.StyleManager.get_default(), original = style.get_color_scheme();
    try {
        style.set_color_scheme(Adw.ColorScheme.FORCE_LIGHT);
        window.set_default_size(620, 680);
        await capture(window, 'standalone-link-compact', directory, review);
        window.set_default_size(430, 600);
        for (let i = 0; i < 30 && window.get_width() > 450; i++) await sleep(100);
        await capture(window, 'standalone-link-narrow', directory, review);
        style.set_color_scheme(Adw.ColorScheme.FORCE_DARK);
        for (let i = 0; i < 30 && !style.get_dark(); i++) await sleep(100);
        await capture(window, 'standalone-link-dark', directory, review);
    } finally { style.set_color_scheme(original); }
}

let current = null;
const pendingUris = [];
function makeReviewWindow(app, repositoryUrl) {
    const window = new Adw.PreferencesWindow({title: 'Extstream', default_width: 430, default_height: 600});
    app.add_window(window);
    const preferences = new ExtstreamPreferencesUI();
    preferences.fillPreferencesWindow(window);
    window.set_default_size(430, 600);
    preferences.openInstallReview(repositoryUrl);
    window.connect('close-request', () => { current = null; return false; });
    print('EXTSTREAM_INSTALL_LINK_TARGET ' + repositoryUrl);
    window.connect('map', () => print('EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED'));
    return {
        window, present: () => window.present(),
        showInstallLinkRefusal: message => preferences.showInstallLinkRefusal(message),
        captureReview: async () => {
            if (preferences._review === null) await waitForPreview(preferences);
            await captureVariants(window, GLib.getenv('EXTSTREAM_LINK_CAPTURE_DIR'), preferences._review);
            print('EXTSTREAM_INSTALL_LINK_REVIEW_CAPTURE_COMPLETE');
        },
        testCancelReview: async () => {
            await waitForPreview(preferences);
            preferences._addView.cancelReviewButton.emit('clicked');
            print('EXTSTREAM_INSTALL_LINK_REVIEW_CANCELLED');
        },
        testApplyNotify: async () => {
            await waitForPreview(preferences);
            preferences._addView.notifyChoice.set_active(true);
            preferences._addView.applyButton.emit('clicked');
            for (let i = 0; i < 400 && preferences._busy; i++) await sleep(25);
            if (preferences._busy || preferences._review !== null || !preferences._addView.reviewStatus.get_label().includes('Added '))
                throw new Error(`Apply failed: ${preferences._addView.reviewStatus.get_label()}`);
            print('EXTSTREAM_INSTALL_LINK_APPLY_COMPLETE');
        },
    };
}
function makeErrorWindow(app, message) {
    const window = new Adw.ApplicationWindow({application: app, title: 'Extstream link', default_width: 420, default_height: 180});
    const box = new Gtk.Box({orientation: Gtk.Orientation.VERTICAL, spacing: 12, margin_top: 24, margin_bottom: 24, margin_start: 24, margin_end: 24});
    box.append(new Gtk.Label({label: 'This link could not be opened safely.', xalign: 0, wrap: true}));
    box.append(new Gtk.Label({label: message, xalign: 0, wrap: true, selectable: true}));
    window.set_content(box);
    return {window, present: () => window.present(), showInstallLinkRefusal: () => {}};
}
const uri = ARGV.length === 2 && ARGV[0] === 'open-install-link' ? ARGV[1] : ARGV.length === 1 ? ARGV[0] : null;
if (uri === null) System.exit(2);
parseInstallUri(uri);
const app = installLinkApplication({
    createReviewWindow: (application, url) => (current = makeReviewWindow(application, url)),
    createErrorWindow: makeErrorWindow,
});
let openCount = 0;
app.connect('open', (_app, files) => {
    openCount++;
    if (openCount > 1 && files.length === 1) {
        const second = files[0].get_uri();
        print('EXTSTREAM_INSTALL_LINK_SECOND_LINK_REFUSED');
        print('EXTSTREAM_INSTALL_LINK_SECOND_URI ' + second);
    }
});
for (const [name, callback] of [
    ['test-close-window', () => { for (const window of app.get_windows()) window.close(); }],
    ['test-apply-notify', () => current?.testApplyNotify().catch(error => print(`EXTSTREAM_INSTALL_LINK_APPLY_FAILED ${error}`))],
    ['test-capture-review', () => current?.captureReview().catch(error => print(`EXTSTREAM_INSTALL_LINK_CAPTURE_FAILED ${error}`))],
    ['test-cancel-review', () => current?.testCancelReview().catch(error => print(`EXTSTREAM_INSTALL_LINK_CANCEL_FAILED ${error}`))],
]) {
    const action = new Gio.SimpleAction({name}); action.connect('activate', callback); app.add_action(action);
}
print('EXTSTREAM_INSTALL_LINK_RAW_URI ' + uri);
app.run([System.programInvocationName, uri]);
