import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import System from 'system';
import ExtstreamPreferencesUI from './preferences-ui.js';
import {setReviewWindowFactory, installLinkApplication, parseInstallUri} from './install-link.js';

function createReviewWindow(app, repositoryUrl) {
    const window = new Adw.PreferencesWindow({title: 'Extstream', default_width: 430, default_height: 600});
    app.add_window(window);
    const preferences = new ExtstreamPreferencesUI();
    preferences.fillPreferencesWindow(window);
    window.set_default_size(430, 600);
    preferences.openInstallReview(repositoryUrl);
    return {window, present: () => window.present(), showInstallLinkRefusal: message => preferences.showInstallLinkRefusal(message)};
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
