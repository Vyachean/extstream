import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import ExtstreamPreferencesUI from './preferences-ui.js';

export default class ExtstreamPreferences extends ExtensionPreferences {
    constructor(metadata) {
        super(metadata);
        this._ui = new ExtstreamPreferencesUI();
    }

    fillPreferencesWindow(window) {
        return this._ui.fillPreferencesWindow(window);
    }

    openInstallReview(repositoryUrl) {
        return this._ui.openInstallReview(repositoryUrl);
    }

    showInstallLinkRefusal(message) {
        return this._ui.showInstallLinkRefusal(message);
    }
}
