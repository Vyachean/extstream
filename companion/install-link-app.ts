import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import System from 'system';
import ExtstreamPreferencesUI from './preferences-ui.js';
import { installLinkApplication, parseInstallUri, type InstallLinkWindow } from './install-link.js';

const REVIEW_WIDTH = 430;
const REVIEW_HEIGHT = 600;
const ERROR_WIDTH = 420;
const ERROR_HEIGHT = 180;
const MARGIN = 24;
const ARGUMENT_COUNT = 1;
const INVALID_ARGUMENT_EXIT = 2;

function createReviewWindow(app: Adw.Application, repositoryUrl: string): InstallLinkWindow {
    // GNOME 51's shipped preferences flow is built around Adw.PreferencesWindow.
    // oxlint-disable-next-line typescript/no-deprecated -- preserve the existing GNOME 51 review window.
    const window = new Adw.PreferencesWindow({
        default_height: REVIEW_HEIGHT,
        default_width: REVIEW_WIDTH,
        title: 'Extstream',
    });
    app.add_window(window);
    const preferences = new ExtstreamPreferencesUI();
    preferences.fillPreferencesWindow(window);
    window.set_default_size(REVIEW_WIDTH, REVIEW_HEIGHT);
    preferences.openInstallReview(repositoryUrl);
    return {
        present: () => {
            window.present();
        },
        showInstallLinkRefusal: (message) => {
            preferences.showInstallLinkRefusal(message);
        },
        window,
    };
}

function createErrorWindow(app: Adw.Application, message: string): InstallLinkWindow {
    const window = new Adw.ApplicationWindow({
        application: app,
        default_height: ERROR_HEIGHT,
        default_width: ERROR_WIDTH,
        title: 'Extstream link',
    });
    const box = new Gtk.Box({
        margin_bottom: MARGIN,
        margin_end: MARGIN,
        margin_start: MARGIN,
        margin_top: MARGIN,
        orientation: Gtk.Orientation.VERTICAL,
        spacing: 12,
    });
    box.append(
        new Gtk.Label({
            label: 'This link could not be opened safely.',
            wrap: true,
            xalign: 0,
        }),
    );
    box.append(
        new Gtk.Label({
            label: message,
            selectable: true,
            wrap: true,
            xalign: 0,
        }),
    );
    window.set_content(box);
    return {
        present: () => {
            window.present();
        },
        // oxlint-disable-next-line eslint/no-empty-function -- error windows have no review refusal area.
        showInstallLinkRefusal: () => {},
        window,
    };
}

// Check raw argv before GApplication receives arguments and creates GFiles.
if (ARGV.length !== ARGUMENT_COUNT) {
    print('Extstream link launcher requires exactly one URI argument.');
    System.exit(INVALID_ARGUMENT_EXIT);
}
const [rawUri] = ARGV;
try {
    parseInstallUri(rawUri);
} catch (error: unknown) {
    const message =
        error instanceof Error ? error.message : 'This Extstream link could not be opened safely.';
    print(message);
    System.exit(INVALID_ARGUMENT_EXIT);
}
installLinkApplication({ createErrorWindow, createReviewWindow }).run([
    System.programInvocationName,
    ...ARGV,
]);
