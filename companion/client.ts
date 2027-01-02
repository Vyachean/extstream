import type Gio from 'gi://Gio';
import { reject, validUrl } from './client-json.js';
import { isReadKind } from './client-io.js';
import { ClientProcess, type ClientDependencies } from './client-process.js';
import type {
    InstallPreview,
    InstallResult,
    SourceAction,
    SourceActionPreview,
    SourceActionResult,
    UpdateMode,
} from './client-review.js';
import type { PendingRow, SourceRow } from './client-views.js';
import {
    createReadView,
    applyInstallWith,
    applySourceActionWith,
    previewInstallWith,
    previewSourceActionWith,
    type ReadView,
} from './client-operations.js';
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export {
    sourceTitle,
    sourceSummary,
    sourceTechnicalDetails,
    validateResponse,
} from './client-views.js';
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export {
    validatePreview,
    validateInstallResult,
    validateSourceActionPreview,
} from './client-review.js';
/** @knipruntime Consumed by the typed companion authorities and emitted modules. */
export type {
    InstallPreview,
    InstallResult,
    SourceAction,
    SourceActionPreview,
    SourceActionResult,
    UpdateMode,
} from './client-review.js';

/** @knipruntime Public internal contract consumed by the companion authorities. */
export interface CompanionClient {
    readonly isValidRepositoryUrl: (value: unknown) => value is string;
    readonly validateExecutable: (
        path: string,
        cancellable?: Gio.Cancellable | null,
    ) => Promise<string>;
    readonly readView: ReadView;
    readonly previewInstall: (
        path: string,
        url: string,
        cancellable?: Gio.Cancellable | null,
    ) => Promise<InstallPreview>;
    readonly applyInstall: (
        path: string,
        preview: InstallPreview,
        mode: UpdateMode,
        cancellable?: Gio.Cancellable | null,
    ) => Promise<InstallResult>;
    readonly previewSourceAction: (
        path: string,
        uuid: string,
        action: SourceAction,
        cancellable?: Gio.Cancellable | null,
    ) => Promise<SourceActionPreview>;
    readonly applySourceAction: (
        path: string,
        preview: SourceActionPreview,
        cancellable?: Gio.Cancellable | null,
    ) => Promise<SourceActionResult>;
}

/** @knipruntime Consumed by the test-only client driver and preferences authorities. */
export function createClient(dependencies: ClientDependencies = {}): CompanionClient {
    const process = new ClientProcess(dependencies);
    return {
        applyInstall: (path, preview, mode, cancellable = null) =>
            applyInstallWith(process, path, preview, mode, cancellable),
        applySourceAction: (path, preview, cancellable = null) =>
            applySourceActionWith(process, path, preview, cancellable),
        isValidRepositoryUrl: (value) => validUrl(value),
        previewInstall: (path, url, cancellable = null) =>
            previewInstallWith(process, path, url, cancellable),
        previewSourceAction: (path, uuid, action, cancellable = null) =>
            previewSourceActionWith(process, path, uuid, action, cancellable),
        readView: createReadView(process),
        validateExecutable: (path, cancellable = null) =>
            process.validateExecutable(path, cancellable),
    };
}

const defaultClient = createClient();
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const isValidRepositoryUrl = (value: unknown): value is string =>
    defaultClient.isValidRepositoryUrl(value);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const validateExecutable = (
    path: string,
    cancellable: Gio.Cancellable | null = null,
): Promise<string> => defaultClient.validateExecutable(path, cancellable);
export function readView(
    path: string,
    kind: 'sources',
    cancellable?: Gio.Cancellable | null,
): Promise<SourceRow[]>;
export function readView(
    path: string,
    kind: 'pending',
    cancellable?: Gio.Cancellable | null,
): Promise<PendingRow[]>;
export function readView(
    path: string,
    kind: 'sources' | 'pending',
    cancellable: Gio.Cancellable | null = null,
): Promise<SourceRow[] | PendingRow[]> {
    if (!isReadKind(kind)) {
        reject('Unsupported Extstream read kind.');
    }
    if (kind === 'sources') {
        return defaultClient.readView(path, 'sources', cancellable);
    }
    return defaultClient.readView(path, 'pending', cancellable);
}
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const previewInstall = (
    path: string,
    url: string,
    cancellable: Gio.Cancellable | null = null,
): Promise<InstallPreview> => defaultClient.previewInstall(path, url, cancellable);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const applyInstall = (
    path: string,
    preview: InstallPreview,
    mode: UpdateMode,
    cancellable: Gio.Cancellable | null = null,
): Promise<InstallResult> => defaultClient.applyInstall(path, preview, mode, cancellable);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const previewSourceAction = (
    path: string,
    uuid: string,
    action: SourceAction,
    cancellable: Gio.Cancellable | null = null,
): Promise<SourceActionPreview> =>
    defaultClient.previewSourceAction(path, uuid, action, cancellable);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const applySourceAction = (
    path: string,
    preview: SourceActionPreview,
    cancellable: Gio.Cancellable | null = null,
): Promise<SourceActionResult> => defaultClient.applySourceAction(path, preview, cancellable);
