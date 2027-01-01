import { reject, validMode, validUrl, validUuid } from './client-json.js';
import { isReadKind, MAX_BYTES } from './client-io.js';
import { ClientFailureError, cleanError } from './client-errors.js';
import { isReviewedInstall, isReviewedSourceAction, isSourceAction, validateInstallResult, validatePreview, validateSourceActionPreview, validateSourceActionResult, } from './client-review.js';
import { validateResponse } from './client-views.js';
export async function readViewWith(process, executablePath, kind, cancellable) {
    if (!isReadKind(kind)) {
        reject('Unsupported Extstream read kind.');
    }
    const output = await process.run(executablePath, [kind, '--json'], cancellable);
    return kind === 'sources'
        ? validateResponse(output, 'sources')
        : validateResponse(output, 'pending');
}
function readClientView(process, path, kind, cancellable) {
    if (!isReadKind(kind)) {
        return reject('Unsupported Extstream read kind.');
    }
    if (kind === 'sources') {
        return readViewWith(process, path, 'sources', cancellable);
    }
    return readViewWith(process, path, 'pending', cancellable);
}
export function createReadView(process) {
    function read(path, kind, cancellable = null) {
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
export async function previewInstallWith(process, executablePath, canonicalUrl, cancellable) {
    if (!validUrl(canonicalUrl)) {
        reject('Repository URL must be a canonical GitHub URL.');
    }
    const output = await process.run(executablePath, ['install', canonicalUrl, '--preview-json'], cancellable);
    return validatePreview(output, canonicalUrl);
}
function validateInstallRequest(preview, requestedMode, cancellable) {
    if (!validMode(requestedMode)) {
        reject('Choose notify or auto explicitly before installing.');
    }
    if (cancellable !== null && cancellable.is_cancelled()) {
        reject('Extstream command was cancelled.');
    }
    if (!isReviewedInstall(preview) || !Object.isFrozen(preview.available_modes)) {
        reject('Install preview must be the immutable validated preview returned by previewInstall.');
    }
    const validated = validatePreview(JSON.stringify(preview), preview.repository_url);
    if (!validated.available_modes.includes(requestedMode)) {
        reject('Requested install mode is not available in the preview.');
    }
    return validated;
}
function validateActionRequest(preview, cancellable) {
    if (!isReviewedSourceAction(preview) || !Object.isFrozen(preview.restrictions)) {
        reject('Source action preview must be the immutable validated preview returned by previewSourceAction.');
    }
    if (cancellable !== null && cancellable.is_cancelled()) {
        reject('Extstream command was cancelled.');
    }
    const validated = validateSourceActionPreview(JSON.stringify(preview), preview.uuid, preview.action);
    if (validated.restrictions.length > 0) {
        reject(`Extstream restricts this source action: ${validated.restrictions.map(cleanError).join('; ')}. ` +
            'Review the source again after resolving the restriction.');
    }
    return validated;
}
function encodeInput(value, message) {
    const input = new TextEncoder().encode(`${JSON.stringify(value)}\n`);
    if (input.length > MAX_BYTES) {
        reject(message);
    }
    return input;
}
function errorMessage(error) {
    return error instanceof Error ? error.message : error;
}
function hasDiagnosis(error) {
    return (error instanceof ClientFailureError && (error.definitiveCliDiagnosis || error.beforeLaunch));
}
export async function applyInstallWith(process, executablePath, preview, requestedMode, cancellable) {
    const validated = validateInstallRequest(preview, requestedMode, cancellable);
    try {
        const argv = ['install', validated.repository_url, '--apply-json', requestedMode];
        const input = encodeInput(validated, 'Install preview exceeds the 256 KiB limit.');
        const output = await process.run(executablePath, argv, cancellable, input, true);
        return validateInstallResult(output, validated, requestedMode);
    }
    catch (error) {
        if (hasDiagnosis(error)) {
            throw error;
        }
        return reject(`${cleanError(errorMessage(error))} Installation outcome may be uncertain; ` +
            'do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.');
    }
}
export async function previewSourceActionWith(process, executablePath, uuid, action, cancellable) {
    if (!validUuid(uuid) || !isSourceAction(action)) {
        reject('Source action requires a valid UUID and notify, auto, or remove.');
    }
    if (cancellable !== null && cancellable.is_cancelled()) {
        reject('Extstream command was cancelled.');
    }
    const output = await process.run(executablePath, ['source-action', uuid, action, '--preview-json'], cancellable);
    return validateSourceActionPreview(output, uuid, action);
}
export async function applySourceActionWith(process, executablePath, preview, cancellable) {
    const validated = validateActionRequest(preview, cancellable);
    try {
        const argv = ['source-action', validated.uuid, validated.action, '--apply-json'];
        const input = encodeInput(validated, 'Source action preview exceeds the 256 KiB limit.');
        const output = await process.run(executablePath, argv, cancellable, input, true);
        return validateSourceActionResult(output, validated);
    }
    catch (error) {
        if (hasDiagnosis(error)) {
            throw error;
        }
        return reject(`${cleanError(errorMessage(error))} Source action outcome may be uncertain; ` +
            'do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.');
    }
}
