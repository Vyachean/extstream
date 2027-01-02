/// <reference types="@girs/gnome-shell/extensions/prefs/ambient" />
import { ExtensionPreferences } from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import type Adw from 'gi://Adw';
import ExtstreamPreferencesUI from './preferences-ui.js';

export default class ExtstreamPreferences extends ExtensionPreferences {
    private ui: ExtstreamPreferencesUI | null = null;

    // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 calls this with Adw.PreferencesWindow.
    public override fillPreferencesWindow(window: Adw.PreferencesWindow): Promise<void> {
        const ui = new ExtstreamPreferencesUI(window, () => this.ui === ui);
        this.ui = ui;
        ui.start();
        return Promise.resolve();
    }

    public openInstallReview(repositoryUrl: string): boolean {
        return this.ui?.openInstallReview(repositoryUrl) ?? false;
    }

    public showInstallLinkRefusal(message: string): void {
        this.ui?.showInstallLinkRefusal(message);
    }
}
