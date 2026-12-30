import Gio from 'gi://Gio';
import Adw from 'gi://Adw';
import GLib from 'gi://GLib';
import {isValidRepositoryUrl} from './client.js';

const MAX_URI_LENGTH = 512;
const URI = /^extstream:\/\/install\/github\/([^/?#]+)\/([^/?#]+)$/;

// Accept only the versioned GitHub repository form. Checking the raw URI before
// constructing a URL rejects normalization, escapes, credentials and ports.
export function parseInstallUri(value) {
    if (typeof value !== 'string' || value.length > MAX_URI_LENGTH || /[\u0000-\u0020\u007f-\u009f]/.test(value))
        throw new Error('This Extstream link is too long or contains invalid characters.');
    const match = URI.exec(value);
    if (!match) throw new Error('This Extstream link is not a supported GitHub repository link.');
    const repositoryUrl = `https://github.com/${match[1].toLowerCase()}/${match[2].toLowerCase()}`;
    if (!isValidRepositoryUrl(repositoryUrl))
        throw new Error('This Extstream link does not name a canonical GitHub owner and repository.');
    return repositoryUrl;
}

function desktopQuote(value) {
    if (typeof value !== 'string' || !value.startsWith('/') || /[\0\r\n%\\]/.test(value) ||
        ['\"', "'", '$', '`'].some(character => value.includes(character)) ||
        GLib.canonicalize_filename(value, null) !== value)
        throw new Error('The trusted Extstream launcher path must be absolute and use supported Desktop Entry characters.');
    return `"${value.replaceAll('\\', '\\\\').replaceAll('"', '\\"')}"`;
}

// The launcher receives one URI argument. The caller owns registration and must
// use a fixture-local applications directory during this prototype.
export function desktopEntry(launcherPath) {
    return [
        '[Desktop Entry]', 'Type=Application', 'Name=Open with Extstream',
        `Exec=${desktopQuote(launcherPath)} %u`,
        'NoDisplay=true', 'Terminal=false', 'MimeType=x-scheme-handler/extstream;', '',
    ].join('\n');
}

export function dispatchInstallUri(uri, reviewWindow) {
    const repositoryUrl = parseInstallUri(uri);
    reviewWindow.openInstallReview(repositoryUrl);
    return repositoryUrl;
}

export function installLinkApplication() {
    const app = new Adw.Application({
        application_id: 'org.vyachean.Extstream.InstallLinkPrototype',
        flags: Gio.ApplicationFlags.HANDLES_OPEN,
    });
    let reviewWindow = null;
    app.connect('open', (_app, files) => {
        if (reviewWindow !== null) {
            // A second process cannot overwrite the current review target.
            print('EXTSTREAM_INSTALL_LINK_SECOND_LINK_REFUSED');
            reviewWindow.showInstallLinkRefusal('Another Extstream review is already open. Finish or close it before opening this link.');
            reviewWindow.present();
            return;
        }
        try {
            const uri = files.length === 1 ? files[0].get_uri() : '';
            const repositoryUrl = parseInstallUri(uri);
            reviewWindow = createReviewWindow(app, repositoryUrl);
            reviewWindow.window.connect('close-request', () => { reviewWindow = null; return false; });
            reviewWindow.present();
        } catch (error) {
            reviewWindow = createErrorWindow(app, String(error.message ?? error));
            reviewWindow.window.connect('close-request', () => { reviewWindow = null; return false; });
            reviewWindow.present();
        }
    });
    return app;
}

// Set by the GNOME fixture entry module so this contract module remains usable
// in parser/desktop-entry tests without importing the Shell preferences module.
let createReviewWindow = null;
let createErrorWindow = null;
export function setReviewWindowFactory(reviewFactory, errorFactory) {
    createReviewWindow = reviewFactory;
    createErrorWindow = errorFactory;
}
