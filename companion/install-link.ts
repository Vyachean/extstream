import Gio from 'gi://Gio';
import type Gtk from 'gi://Gtk';
import Adw from 'gi://Adw';
import { isValidRepositoryUrl } from './client.js';

const URI = /^extstream:\/\/install\/github\/(?<owner>[^/?#]+)\/(?<repository>[^/?#]+)$/u;
const OWNER = /^(?!-)[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?$/u;
const REPOSITORY = /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/u;
const URI_LENGTH_LIMIT = 512;
const CONTROL_CHARACTER_MAX = 32;
const ASCII_DELETE = 127;
const C1_CONTROL_MAX = 159;

export interface InstallLinkWindow {
    readonly window: Gtk.Window;
    readonly present: () => void;
    readonly showInstallLinkRefusal: (message: string) => void;
}

export interface InstallLinkFactories {
    readonly createReviewWindow: (app: Adw.Application, repositoryUrl: string) => InstallLinkWindow;
    readonly createErrorWindow: (app: Adw.Application, message: string) => InstallLinkWindow;
}

function messageFor(error: unknown): string {
    if (error instanceof Error) {
        return error.message;
    }
    if (typeof error === 'object' && error !== null && 'message' in error) {
        const { message } = error;
        return typeof message === 'string' ? message : 'This link could not be opened safely.';
    }
    return typeof error === 'string' ? error : 'This link could not be opened safely.';
}

function hasControlCharacter(value: string): boolean {
    for (const character of value) {
        const codePoint = character.codePointAt(0);
        if (
            codePoint !== undefined &&
            (codePoint <= CONTROL_CHARACTER_MAX ||
                (codePoint >= ASCII_DELETE && codePoint <= C1_CONTROL_MAX))
        ) {
            return true;
        }
    }
    return false;
}

// Validate the raw ASCII URI before GFile or URL normalization can hide its spelling.
export function parseInstallUri(value: unknown): string {
    if (
        typeof value !== 'string' ||
        value.length > URI_LENGTH_LIMIT ||
        hasControlCharacter(value)
    ) {
        throw new Error('This Extstream link is too long or contains invalid characters.');
    }
    const match = URI.exec(value);
    const owner = match?.groups?.['owner'];
    const repository = match?.groups?.['repository'];
    if (owner === undefined || repository === undefined) {
        throw new Error('This Extstream link is not a supported GitHub repository link.');
    }
    if (
        !OWNER.test(owner) ||
        !REPOSITORY.test(repository) ||
        repository === '.' ||
        repository === '..' ||
        repository.toLowerCase().endsWith('.git')
    ) {
        throw new Error(
            'This Extstream link does not name a canonical GitHub owner and repository.',
        );
    }
    const repositoryUrl = `https://github.com/${owner.toLowerCase()}/${repository.toLowerCase()}`;
    if (!isValidRepositoryUrl(repositoryUrl)) {
        throw new Error(
            'This Extstream link does not name a canonical GitHub owner and repository.',
        );
    }
    return repositoryUrl;
}

export function installLinkApplication(factories: InstallLinkFactories): Adw.Application {
    const app = new Adw.Application({
        application_id: 'org.vyachean.Extstream.InstallLink',
        flags: Gio.ApplicationFlags.HANDLES_OPEN,
    });
    let reviewWindow: InstallLinkWindow | null = null;
    app.connect('open', (_application, files: Gio.File[]) => {
        if (reviewWindow !== null) {
            reviewWindow.showInstallLinkRefusal(
                'Another Extstream review is already open. Finish or close it before opening this link.',
            );
            reviewWindow.present();
            return;
        }
        let target: InstallLinkWindow;
        try {
            const uri = files.length === 1 ? (files[0]?.get_uri() ?? '') : '';
            target = factories.createReviewWindow(app, parseInstallUri(uri));
        } catch (error: unknown) {
            target = factories.createErrorWindow(app, messageFor(error));
        }
        reviewWindow = target;
        target.window.connect('close-request', () => {
            if (reviewWindow === target) {
                reviewWindow = null;
            }
            return false;
        });
        target.present();
    });
    return app;
}
