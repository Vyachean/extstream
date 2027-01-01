import { exactFields, parseJson, record, reject, validId, validMode, validUrl, validUuid, } from './client-json.js';
const INSTALL_FIELDS = [
    'format',
    'version',
    'repository_url',
    'repository_id',
    'owner_id',
    'uuid',
    'display_name',
    'release_tag',
    'release_id',
    'asset_name',
    'asset_id',
    'digest',
    'gnome_major',
    'registered_only',
    'existing_mode',
    'available_modes',
];
const ACTION_FIELDS = [
    'format',
    'version',
    'uuid',
    'action',
    'repository_url',
    'repository_id',
    'owner_id',
    'release_tag',
    'release_id',
    'asset_id',
    'digest',
    'current_mode',
    'verified_baseline',
    'pending',
    'has_previous',
    'restrictions',
    'warning',
    'state_binding',
];
const TWO_AVAILABLE_MODES = 2;
const INSTALL_RESULT_FIELDS = ['format', 'version', 'uuid', 'installed_tag', 'mode'];
const ACTION_RESULT_FIELDS = ['format', 'version', 'uuid', 'action'];
const actions = new Set(['notify', 'auto', 'remove']);
const reviewedInstalls = new WeakSet();
const reviewedActions = new WeakSet();
export function isSourceAction(value) {
    return typeof value === 'string' && actions.has(value);
}
function digest(value) {
    return typeof value === 'string' && /^sha256:[0-9a-f]{64}$/u.test(value);
}
function stringArray(value) {
    return Array.isArray(value) && value.every((item) => typeof item === 'string');
}
function requiredString(value) {
    return typeof value === 'string' && value.length > 0;
}
function freezeDeep(value) {
    if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
        Object.freeze(value);
        for (const child of Object.values(value)) {
            freezeDeep(child);
        }
    }
    return value;
}
function validInstallIdentity(data, expectedUrl) {
    return (validUrl(data.repository_url) &&
        data.repository_url === expectedUrl &&
        validId(data.repository_id) &&
        validId(data.owner_id) &&
        validUuid(data.uuid) &&
        requiredString(data.display_name) &&
        requiredString(data.release_tag) &&
        validId(data.release_id) &&
        requiredString(data.asset_name) &&
        validId(data.asset_id) &&
        digest(data.digest));
}
function validInstallFlags(data) {
    return (typeof data.gnome_major === 'number' &&
        Number.isInteger(data.gnome_major) &&
        data.gnome_major >= 1 &&
        typeof data.registered_only === 'boolean' &&
        (data.existing_mode === null || validMode(data.existing_mode)) &&
        data.registered_only === (data.existing_mode !== null));
}
function validInstallPreview(data, expectedUrl) {
    return (data.format === 'extstream-companion-install-preview' &&
        data.version === 1 &&
        validInstallIdentity(data, expectedUrl) &&
        validInstallFlags(data) &&
        Array.isArray(data.available_modes) &&
        data.available_modes.length === TWO_AVAILABLE_MODES &&
        data.available_modes[0] === 'notify' &&
        data.available_modes[1] === 'auto');
}
export function validatePreview(raw, expectedUrl) {
    const data = record(parseJson(raw));
    if (data === null || !exactFields(data, INSTALL_FIELDS)) {
        reject('Extstream returned an invalid install preview schema.');
    }
    if (!validInstallPreview(data, expectedUrl)) {
        reject('Extstream returned an invalid install preview.');
    }
    const reviewed = freezeDeep(data);
    reviewedInstalls.add(reviewed);
    return reviewed;
}
export function isReviewedInstall(value) {
    return (value !== null &&
        typeof value === 'object' &&
        reviewedInstalls.has(value) &&
        Object.isFrozen(value));
}
export function validateInstallResult(raw, preview, requestedMode) {
    const data = record(parseJson(raw));
    if (data === null ||
        !exactFields(data, INSTALL_RESULT_FIELDS) ||
        data.format !== 'extstream-companion-install-result' ||
        data.version !== 1 ||
        !validUuid(data.uuid) ||
        data.uuid !== preview.uuid ||
        typeof data.installed_tag !== 'string' ||
        data.installed_tag !== preview.release_tag ||
        !validMode(data.mode) ||
        data.mode !== requestedMode) {
        reject('Extstream returned an invalid or mismatched install result. Installation outcome may be uncertain; inspect with extstream list and extstream doctor.');
    }
    return {
        format: 'extstream-companion-install-result',
        installed_tag: data.installed_tag,
        mode: data.mode,
        uuid: data.uuid,
        version: 1,
    };
}
function validSourceAction(data, expectedUuid, expectedAction) {
    return (data.format === 'extstream-companion-source-action-preview' &&
        data.version === 1 &&
        validUuid(expectedUuid) &&
        data.uuid === expectedUuid &&
        data.action === expectedAction &&
        validUrl(data.repository_url) &&
        validId(data.repository_id) &&
        validId(data.owner_id) &&
        requiredString(data.release_tag) &&
        validId(data.release_id) &&
        validId(data.asset_id) &&
        digest(data.digest) &&
        validMode(data.current_mode) &&
        typeof data.verified_baseline === 'boolean' &&
        typeof data.pending === 'boolean' &&
        typeof data.has_previous === 'boolean' &&
        stringArray(data.restrictions) &&
        typeof data.warning === 'string' &&
        digest(data.state_binding));
}
export function validateSourceActionPreview(raw, expectedUuid, expectedAction) {
    if (!isSourceAction(expectedAction)) {
        reject('Extstream returned an invalid source action preview.');
    }
    const data = record(parseJson(raw));
    if (data === null || !exactFields(data, ACTION_FIELDS)) {
        reject('Extstream returned an invalid source action preview schema.');
    }
    if (!validSourceAction(data, expectedUuid, expectedAction)) {
        reject('Extstream returned an invalid source action preview.');
    }
    const reviewed = freezeDeep(data);
    reviewedActions.add(reviewed);
    return reviewed;
}
export function isReviewedSourceAction(value) {
    return (value !== null &&
        typeof value === 'object' &&
        reviewedActions.has(value) &&
        Object.isFrozen(value));
}
export function validateSourceActionResult(raw, preview) {
    const data = record(parseJson(raw));
    if (data === null ||
        !exactFields(data, ACTION_RESULT_FIELDS) ||
        data.format !== 'extstream-companion-source-action-result' ||
        data.version !== 1 ||
        !validUuid(data.uuid) ||
        data.uuid !== preview.uuid ||
        data.action !== preview.action) {
        reject('Extstream returned an invalid or mismatched source action result. Source state may be uncertain; inspect with extstream list and extstream doctor.');
    }
    return {
        action: preview.action,
        format: 'extstream-companion-source-action-result',
        uuid: data.uuid,
        version: 1,
    };
}
