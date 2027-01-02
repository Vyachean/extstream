import type Gio from 'gi://Gio';
import { reject, validMode, validUrl, validUuid } from './client-json.js';
import { isReadKind, MAX_BYTES } from './client-io.js';
import { ClientFailureError, cleanError } from './client-errors.js';
import type { ClientProcess } from './client-process.js';
import {
    isReviewedInstall,
    isReviewedSourceAction,
    isSourceAction,
    validateInstallResult,
    validatePreview,
    validateSourceActionPreview,
    validateSourceActionResult,
    type InstallPreview,
    type InstallResult,
    type SourceAction,
    type SourceActionPreview,
    type SourceActionResult,
    type UpdateMode,
} from './client-review.js';
import { validateResponse, type PendingRow, type SourceRow } from './client-views.js';

declare class TextEncoder {
    public encode(input?: string): Uint8Array;
}

export async function readViewWith(
    process: ClientProcess,
    executablePath: string,
    kind: 'sources' | 'pending',
    cancellable: Gio.Cancellable | null,
): Promise<SourceRow[] | PendingRow[]> {
    if (!isReadKind(kind)) {
        reject('Unsupported Extstream read kind.');
    }
    const output = await process.run(executablePath, [kind, '--json'], cancellable);
    return kind === 'sources'
        ? validateResponse(output, 'sources')
        : validateResponse(output, 'pending');
}

function readClientView(
    process: ClientProcess,
    path: string,
    kind: 'sources',
    cancellable: Gio.Cancellable | null,
): Promise<SourceRow[]>;
function readClientView(
    process: ClientProcess,
    path: string,
    kind: 'pending',
    cancellable: Gio.Cancellable | null,
): Promise<PendingRow[]>;
function readClientView(
    process: ClientProcess,
    path: string,
    kind: 'sources' | 'pending',
    cancellable: Gio.Cancellable | null,
): Promise<SourceRow[] | PendingRow[]> {
    if (!isReadKind(kind)) {
        return reject('Unsupported Extstream read kind.');
    }
    if (kind === 'sources') {
        return readViewWith(process, path, 'sources', cancellable);
    }
    return readViewWith(process, path, 'pending', cancellable);
}

export interface ReadView {
    (path: string, kind: 'sources', cancellable?: Gio.Cancellable | null): Promise<SourceRow[]>;
    (path: string, kind: 'pending', cancellable?: Gio.Cancellable | null): Promise<PendingRow[]>;
}

export function createReadView(process: ClientProcess): ReadView {
    function read(
        path: string,
        kind: 'sources',
        cancellable?: Gio.Cancellable | null,
    ): Promise<SourceRow[]>;
    function read(
        path: string,
        kind: 'pending',
        cancellable?: Gio.Cancellable | null,
    ): Promise<PendingRow[]>;
    function read(
        path: string,
        kind: 'sources' | 'pending',
        cancellable: Gio.Cancellable | null = null,
    ): Promise<SourceRow[] | PendingRow[]> {
        if (!isReadKind(kind)) {
            return reject('Unsupported Extstream read kind.');
        }
        if (kind === 'sources') {
            return readClientView(process, path, 'sources', cancellable);
        }
        return readClientView(process, path, 'pending', cancellable);
    }
    return read;
}

export async function previewInstallWith(
    process: ClientProcess,
    executablePath: string,
    canonicalUrl: string,
    cancellable: Gio.Cancellable | null,
): Promise<InstallPreview> {
    if (!validUrl(canonicalUrl)) {
        reject('Repository URL must be a canonical GitHub URL.');
    }
    const output = await process.run(
        executablePath,
        ['install', canonicalUrl, '--preview-json'],
        cancellable,
    );
    return validatePreview(output, canonicalUrl);
}

function validateInstallRequest(
    preview: InstallPreview,
    requestedMode: UpdateMode,
    cancellable: Gio.Cancellable | null,
): InstallPreview {
    if (!validMode(requestedMode)) {
        reject('Choose notify or auto explicitly before installing.');
    }
    if (cancellable !== null && cancellable.is_cancelled()) {
        reject('Extstream command was cancelled.');
    }
    if (!isReviewedInstall(preview) || !Object.isFrozen(preview.available_modes)) {
        reject(
            'Install preview must be the immutable validated preview returned by previewInstall.',
        );
    }
    const validated = validatePreview(JSON.stringify(preview), preview.repository_url);
    if (!validated.available_modes.includes(requestedMode)) {
        reject('Requested install mode is not available in the preview.');
    }
    return validated;
}

function validateActionRequest(
    preview: SourceActionPreview,
    cancellable: Gio.Cancellable | null,
): SourceActionPreview {
    if (!isReviewedSourceAction(preview) || !Object.isFrozen(preview.restrictions)) {
        reject(
            'Source action preview must be the immutable validated preview returned by previewSourceAction.',
        );
    }
    if (cancellable !== null && cancellable.is_cancelled()) {
        reject('Extstream command was cancelled.');
    }
    const validated = validateSourceActionPreview(
        JSON.stringify(preview),
        preview.uuid,
        preview.action,
    );
    if (validated.restrictions.length > 0) {
        reject(
            `Extstream restricts this source action: ${validated.restrictions.map(cleanError).join('; ')}. ` +
                'Review the source again after resolving the restriction.',
        );
    }
    return validated;
}

function encodeInput(value: object, message: string): Uint8Array {
    const input = new TextEncoder().encode(`${JSON.stringify(value)}\n`);
    if (input.length > MAX_BYTES) {
        reject(message);
    }
    return input;
}

function errorMessage(error: unknown): unknown {
    return error instanceof Error ? error.message : error;
}

function hasDiagnosis(error: unknown): boolean {
    return (
        error instanceof ClientFailureError && (error.definitiveCliDiagnosis || error.beforeLaunch)
    );
}

export async function applyInstallWith(
    process: ClientProcess,
    executablePath: string,
    preview: InstallPreview,
    requestedMode: UpdateMode,
    cancellable: Gio.Cancellable | null,
): Promise<InstallResult> {
    const validated = validateInstallRequest(preview, requestedMode, cancellable);
    try {
        const argv = ['install', validated.repository_url, '--apply-json', requestedMode];
        const input = encodeInput(validated, 'Install preview exceeds the 256 KiB limit.');
        const output = await process.run(executablePath, argv, cancellable, input, true);
        return validateInstallResult(output, validated, requestedMode);
    } catch (error: unknown) {
        if (hasDiagnosis(error)) {
            throw error;
        }
        return reject(
            `${cleanError(errorMessage(error))} Installation outcome may be uncertain; ` +
                'do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.',
        );
    }
}

export async function previewSourceActionWith(
    process: ClientProcess,
    executablePath: string,
    uuid: string,
    action: SourceAction,
    cancellable: Gio.Cancellable | null,
): Promise<SourceActionPreview> {
    if (!validUuid(uuid) || !isSourceAction(action)) {
        reject('Source action requires a valid UUID and notify, auto, or remove.');
    }
    if (cancellable !== null && cancellable.is_cancelled()) {
        reject('Extstream command was cancelled.');
    }
    const output = await process.run(
        executablePath,
        ['source-action', uuid, action, '--preview-json'],
        cancellable,
    );
    return validateSourceActionPreview(output, uuid, action);
}

export async function applySourceActionWith(
    process: ClientProcess,
    executablePath: string,
    preview: SourceActionPreview,
    cancellable: Gio.Cancellable | null,
): Promise<SourceActionResult> {
    const validated = validateActionRequest(preview, cancellable);
    try {
        const argv = ['source-action', validated.uuid, validated.action, '--apply-json'];
        const input = encodeInput(validated, 'Source action preview exceeds the 256 KiB limit.');
        const output = await process.run(executablePath, argv, cancellable, input, true);
        return validateSourceActionResult(output, validated);
    } catch (error: unknown) {
        if (hasDiagnosis(error)) {
            throw error;
        }
        return reject(
            `${cleanError(errorMessage(error))} Source action outcome may be uncertain; ` +
                'do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.',
        );
    }
}
