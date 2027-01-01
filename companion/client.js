import { reject, validUrl } from './client-json.js';
import { isReadKind } from './client-io.js';
import { ClientProcess } from './client-process.js';
import { createReadView, applyInstallWith, applySourceActionWith, previewInstallWith, previewSourceActionWith, } from './client-operations.js';
export { sourceTitle, sourceSummary, sourceTechnicalDetails, validateResponse, } from './client-views.js';
export { validatePreview, validateInstallResult, validateSourceActionPreview, } from './client-review.js';
export function createClient(dependencies = {}) {
    const process = new ClientProcess(dependencies);
    return {
        applyInstall: (path, preview, mode, cancellable = null) => applyInstallWith(process, path, preview, mode, cancellable),
        applySourceAction: (path, preview, cancellable = null) => applySourceActionWith(process, path, preview, cancellable),
        isValidRepositoryUrl: (value) => validUrl(value),
        previewInstall: (path, url, cancellable = null) => previewInstallWith(process, path, url, cancellable),
        previewSourceAction: (path, uuid, action, cancellable = null) => previewSourceActionWith(process, path, uuid, action, cancellable),
        readView: createReadView(process),
        validateExecutable: (path, cancellable = null) => process.validateExecutable(path, cancellable),
    };
}
const defaultClient = createClient();
export const isValidRepositoryUrl = (value) => defaultClient.isValidRepositoryUrl(value);
export const validateExecutable = (path, cancellable = null) => defaultClient.validateExecutable(path, cancellable);
export function readView(path, kind, cancellable = null) {
    if (!isReadKind(kind)) {
        reject('Unsupported Extstream read kind.');
    }
    if (kind === 'sources') {
        return defaultClient.readView(path, 'sources', cancellable);
    }
    return defaultClient.readView(path, 'pending', cancellable);
}
export const previewInstall = (path, url, cancellable = null) => defaultClient.previewInstall(path, url, cancellable);
export const applyInstall = (path, preview, mode, cancellable = null) => defaultClient.applyInstall(path, preview, mode, cancellable);
export const previewSourceAction = (path, uuid, action, cancellable = null) => defaultClient.previewSourceAction(path, uuid, action, cancellable);
export const applySourceAction = (path, preview, cancellable = null) => defaultClient.applySourceAction(path, preview, cancellable);
