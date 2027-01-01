import type Adw from 'gi://Adw';

/** Transitional contract for the three legacy preferences UI methods used by install links. */
export default class ExtstreamPreferencesUI {
    fillPreferencesWindow(window: Adw.PreferencesWindow): void;
    openInstallReview(repositoryUrl: string): boolean;
    showInstallLinkRefusal(message: string): void;
}
