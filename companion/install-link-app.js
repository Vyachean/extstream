import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import ExtstreamPreferences from './prefs.js';
import {setReviewWindowFactory, installLinkApplication} from './install-link.js';

const metadata = {
    uuid: 'extstream@vyachean.github.io',
    name: 'Extstream',
    version: 1,
};

function createReviewWindow(app, repositoryUrl) {
    const window = new Adw.PreferencesWindow({title: 'Extstream', default_width: 620, default_height: 680});
    app.add_window(window);
    const preferences = new ExtstreamPreferences(metadata);
    preferences.fillPreferencesWindow(window);
    preferences.openInstallReview(repositoryUrl);
    return {
        window,
        present: () => window.present(),
        showInstallLinkRefusal: message => preferences.showInstallLinkRefusal(message),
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
installLinkApplication().run(ARGV);
