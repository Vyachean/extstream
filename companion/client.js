import { reject, validUrl } from './client-json.js';
import { isReadKind } from './client-io.js';
import { ClientProcess } from './client-process.js';
import { createReadView, applyInstallWith, applySourceActionWith, previewInstallWith, previewSourceActionWith, } from './client-operations.js';
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export { sourceTitle, sourceSummary, sourceTechnicalDetails, validateResponse, } from './client-views.js';
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export { validatePreview, validateInstallResult, validateSourceActionPreview, } from './client-review.js';
/** @knipruntime Consumed by the test-only client driver and preferences authorities. */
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
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const isValidRepositoryUrl = (value) => defaultClient.isValidRepositoryUrl(value);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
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
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const previewInstall = (path, url, cancellable = null) => defaultClient.previewInstall(path, url, cancellable);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const applyInstall = (path, preview, mode, cancellable = null) => defaultClient.applyInstall(path, preview, mode, cancellable);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const previewSourceAction = (path, uuid, action, cancellable = null) => defaultClient.previewSourceAction(path, uuid, action, cancellable);
/** @knipruntime Consumed through the checked-in sibling JavaScript modules. */
export const applySourceAction = (path, preview, cancellable = null) => defaultClient.applySourceAction(path, preview, cancellable);
