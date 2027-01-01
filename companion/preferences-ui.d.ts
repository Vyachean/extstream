import type Adw from 'gi://Adw';
import type Gio from 'gi://Gio';
import type { CompanionClient } from './client.js';
import type { AddReviewView } from './preferences-add-view.js';
import type { InstallReviewCallbacks, InstallReviewView } from './preferences-install-flow.js';

type IsAssignable<From, To> = From extends To ? true : false;
type Assert<T extends true> = T;

/** Compile-only assertion for the real GNOME view and client callback boundary. */
export type InstallReviewCompositionCheck = [
    Assert<IsAssignable<AddReviewView, InstallReviewView>>,
    Assert<
        IsAssignable<
            InstallReviewCallbacks<Gio.Cancellable>['onPreview'],
            (
                url: string,
                cancellable: Gio.Cancellable,
            ) => ReturnType<CompanionClient['previewInstall']>
        >
    >,
    Assert<
        IsAssignable<
            InstallReviewCallbacks<Gio.Cancellable>['applyInstall'],
            (
                preview: Parameters<CompanionClient['applyInstall']>[1],
                mode: Parameters<CompanionClient['applyInstall']>[2],
                cancellable: Gio.Cancellable,
            ) => ReturnType<CompanionClient['applyInstall']>
        >
    >,
];

/** Transitional contract for the three legacy preferences UI methods used by install links. */
export default class ExtstreamPreferencesUI {
    fillPreferencesWindow(window: Adw.PreferencesWindow): void;
    openInstallReview(repositoryUrl: string): boolean;
    showInstallLinkRefusal(message: string): void;
}
