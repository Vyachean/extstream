import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import ExtstreamPreferencesUI from './preferences-ui.js';

export default class ExtstreamPreferences extends ExtensionPreferences {
    constructor(metadata) {
        super(metadata);
        this._ui = new ExtstreamPreferencesUI();
        // Keep the existing Shell preferences object as the canonical adapter
        // while its GTK controller owns all page state and callbacks.
        return new Proxy(this, {
            get: (target, property, receiver) => {
                if (Reflect.has(target, property))
                    return Reflect.get(target, property, receiver);
                const value = Reflect.get(this._ui, property, this._ui);
                return typeof value === 'function' ? value.bind(this._ui) : value;
            },
            set: (target, property, value, receiver) => {
                if (Reflect.has(target, property))
                    return Reflect.set(target, property, value, receiver);
                return Reflect.set(this._ui, property, value, this._ui);
            },
        });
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
