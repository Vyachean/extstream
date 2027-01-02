/// <reference types="@girs/gnome-shell/extensions/prefs/ambient" />
import { ExtensionPreferences } from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import ExtstreamPreferencesUI from './preferences-ui.js';
export default class ExtstreamPreferences extends ExtensionPreferences {
    ui = null;
    // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 calls this with Adw.PreferencesWindow.
    fillPreferencesWindow(window) {
        const ui = new ExtstreamPreferencesUI(window, () => this.ui === ui);
        this.ui = ui;
        ui.start();
        return Promise.resolve();
    }
    openInstallReview(repositoryUrl) {
        return this.ui?.openInstallReview(repositoryUrl) ?? false;
    }
    showInstallLinkRefusal(message) {
        this.ui?.showInstallLinkRefusal(message);
    }
}
