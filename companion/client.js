import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

export function sourceTitle(row) {
    if (typeof row.display_name === 'string' && row.display_name.length > 0 &&
        [...row.display_name].length <= 80 && /^[\p{L}\p{N} _.+()\-]+$/u.test(row.display_name))
        return row.display_name;
    const local = row.uuid.split('@', 1)[0];
    return local || row.uuid;
}

function boundedText(value) {
    if (value === null || value === undefined) return null;
    const text = String(value).replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ');
    return [...text].length > 80 ? `${[...text].slice(0, 79).join('')}…` : text;
}

export function sourceSummary(row) {
    const mode = row.mode === 'auto' ? 'Automatic updates' : 'Notify me';
    if (row.state === 'pending')
        return `Update ready · ${boundedText(row.available_version) ?? 'version unavailable'}${row.mode === 'auto' ? ' · restart may be needed' : ' · restart to apply'}`;
    if (row.state === 'conflict') return `Needs attention · ${mode}`;
    if (row.state === 'registered') return `Registered · ${mode}`;
    if (row.state === 'unknown') return `Status unavailable · ${mode}`;
    if (row.installed_version !== null) return `${boundedText(row.installed_version)} · ${mode}`;
    return `Installed · ${mode}`;
}

export function sourceTechnicalDetails(row) {
    return [
        `UUID: ${row.uuid}`,
        `Repository: ${row.url}`,
        `Mode: ${row.mode === 'auto' ? 'Automatic updates' : 'Notify me'}`,
        `Installed version: ${boundedText(row.installed_version) ?? 'Unknown'}`,
        `Available version: ${boundedText(row.available_version) ?? 'None recorded'}`,
        `State: ${row.state}`,
    ].join('\n');
}

const MAX_BYTES = 256 * 1024;
const DEADLINE_MS = 30_000;
const URL = /^https:\/\/github\.com\/([^/]+)\/([^/]+)$/;
const PREVIEW_FORMAT = 'extstream-companion-install-preview';
const RESULT_FORMAT = 'extstream-companion-install-result';
const PREVIEW_FIELDS = [
    'format', 'version', 'repository_url', 'repository_id', 'owner_id', 'uuid',
    'display_name', 'release_tag', 'release_id', 'asset_name', 'asset_id',
    'digest', 'gnome_major', 'registered_only', 'existing_mode', 'available_modes',
];
let activeOwner = null;
const reviewedPreviews = new WeakSet();
const SOURCE_ACTION_PREVIEW_FORMAT = 'extstream-companion-source-action-preview';
const SOURCE_ACTION_RESULT_FORMAT = 'extstream-companion-source-action-result';
const SOURCE_ACTION_PREVIEW_FIELDS = [
    'format', 'version', 'uuid', 'action', 'repository_url', 'repository_id',
    'owner_id', 'release_tag', 'release_id', 'asset_id', 'digest', 'current_mode',
    'verified_baseline', 'pending', 'has_previous', 'restrictions', 'warning',
    'state_binding',
];
const SOURCE_ACTIONS = ['notify', 'auto', 'remove'];
const reviewedSourceActions = new WeakSet();
let deadlineMs = DEADLINE_MS;
function queryMetadata(file, cancellable) {
    return new Promise((resolve, rejectPromise) => file.query_info_async(
        'standard::type,standard::is-symlink,unix::uid,unix::mode',
        Gio.FileQueryInfoFlags.NOFOLLOW_SYMLINKS, GLib.PRIORITY_DEFAULT, cancellable,
        (source, result) => {
            try { resolve(source.query_info_finish(result)); }
            catch (error) { rejectPromise(error); }
        }));
}
let metadataQuery = queryMetadata;
let sourceHooks = null;

function validUuid(value) {
    if (typeof value !== 'string' || value.length > 255 || value.split('@').length !== 2) return false;
    return value.split('@').every(part => part !== '' && part !== '.' && part !== '..' && !/[^A-Za-z0-9._-]/.test(part));
}
function validUrl(value) {
    if (typeof value !== 'string') return false;
    const match = URL.exec(value);
    if (!match) return false;
    const [, owner, repository] = match;
    return value === value.toLowerCase() && !/[\u0000-\u001f\u007f-\u009f]/.test(value) &&
        owner.length >= 1 && owner.length <= 39 && !owner.startsWith('-') && !owner.endsWith('-') && !owner.includes('--') &&
        /^[A-Za-z0-9-]+$/.test(owner) && repository.length >= 1 && repository.length <= 100 &&
        /^[A-Za-z0-9]/.test(repository) && repository !== '.' &&
        repository !== '..' && !repository.toLowerCase().endsWith('.git') && /^[A-Za-z0-9_.-]+$/.test(repository);
}
export function isValidRepositoryUrl(value) {
    return validUrl(value);
}
function reject(message) { throw new Error(message); }
function releaseOwner(owner) { if (activeOwner === owner) activeOwner = null; }
function mode(value) { return value === 'notify' || value === 'auto'; }
function validId(value) { return typeof value === 'string' && /^(0|[1-9][0-9]*)$/.test(value) && BigInt(value) > 0n && BigInt(value) <= 18446744073709551615n; }

export async function validateExecutable(path, cancellable = null) {
    if (typeof path !== 'string' || !GLib.path_is_absolute(path)) reject('Extstream setup has not selected a trusted executable. Run extstream setup.');
    if (GLib.canonicalize_filename(path, null) !== path || path.includes('//'))
        reject('Configured Extstream executable path is not canonical; refusing to run it. ' +
            'Resolve the trusted installation path, then sign out and back in normally to refresh the companion.');
    const uid = new Gio.Credentials().get_unix_user();
    const parts = path.split('/').filter(Boolean);
    if (parts.length === 0) reject('Configured Extstream executable is not a regular executable; refusing to run it.');
    let file = Gio.File.new_for_path('/');
    for (let i = 0; i < parts.length; i++) {
        file = file.get_child(parts[i]);
        let info;
        try {
            info = await metadataQuery(file, cancellable);
        }
        catch (error) {
            if (cancellable?.is_cancelled()) throw error;
            reject('Configured Extstream executable is missing or inaccessible. ' +
                'If Extstream was just upgraded, sign out and back in normally for the login refresh; ' +
                'otherwise run `extstream refresh-companion` from the current trusted launcher.');
        }
        if (!info.has_attribute('unix::uid') || !info.has_attribute('unix::mode')) reject('Configured Extstream executable path has incomplete file metadata; refusing to run it.');
        const permissions = info.get_attribute_uint32('unix::mode');
        if (info.get_is_symlink() || ![uid, 0].includes(info.get_attribute_uint32('unix::uid')) ||
            (permissions & 0o022) !== 0)
            reject('Configured Extstream executable path has unsafe ownership or permissions; ' +
                'refusing to run it. Resolve the installation trust issue before retrying.');
        if (i + 1 < parts.length && info.get_file_type() !== Gio.FileType.DIRECTORY) reject('A component of the configured Extstream path is not a directory.');
        if (i + 1 === parts.length && (info.get_file_type() !== Gio.FileType.REGULAR ||
            (permissions & 0o111) === 0))
            reject('Configured Extstream executable is not a regular executable; ' +
                'refusing to run it.');
    }
    return path;
}

async function readBounded(stream, cancellable = null) {
    const chunks = []; let size = 0; let overflow = false;
    while (true) {
        const bytes = await new Promise((resolve, rejectPromise) => stream.read_bytes_async(8192, GLib.PRIORITY_DEFAULT, cancellable, (s, result) => {
            try { resolve(s.read_bytes_finish(result)); } catch (error) { rejectPromise(error); }
        }));
        const data = bytes.get_data();
        if (data.length === 0) break;
        size += data.length;
        if (size > MAX_BYTES) overflow = true;
        else if (!overflow) chunks.push(new Uint8Array(data));
    }
    if (overflow) reject('Extstream output exceeded the 256 KiB limit.');
    const merged = new Uint8Array(size); let offset = 0;
    for (const chunk of chunks) { merged.set(chunk, offset); offset += chunk.length; }
    return new TextDecoder('utf-8', {fatal: true}).decode(merged);
}
function cleanError(value) { return String(value).replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ').replace(/\s+/g, ' ').slice(0, 4096).trim(); }

function assertNoDuplicateKeys(text) {
    let i = 0;
    const ws = () => { while (/\s/.test(text[i] ?? '') && i < text.length) i++; };
    const string = () => {
        const start = i++;
        while (i < text.length) { if (text[i] === '\\') i += 2; else if (text[i++] === '"') break; }
        return JSON.parse(text.slice(start, i));
    };
    const value = () => {
        ws();
        if (text[i] === '{') {
            i++; ws(); const keys = new Set();
            if (text[i] === '}') { i++; return; }
            while (i < text.length) {
                ws(); const key = string(); if (keys.has(key)) reject('Extstream returned duplicate JSON fields.'); keys.add(key);
                ws(); if (text[i++] !== ':') reject('Extstream returned malformed JSON.'); value(); ws();
                if (text[i] === '}') { i++; return; } if (text[i++] !== ',') reject('Extstream returned malformed JSON.');
            }
            reject('Extstream returned malformed JSON.');
        } else if (text[i] === '[') {
            i++; ws(); if (text[i] === ']') { i++; return; }
            while (true) {
                value(); ws(); if (text[i] === ']') { i++; return; }
                if (text[i++] !== ',') reject('Extstream returned malformed JSON.');
            }
        }
        else if (text[i] === '"') string();
        else { const start = i; while (i < text.length && !/[\s,}\]]/.test(text[i])) i++; if (start === i) reject('Extstream returned malformed JSON.'); }
    };
    value(); ws(); if (i !== text.length) reject('Extstream returned malformed JSON.');
}
function parseJson(raw) {
    try { assertNoDuplicateKeys(raw); return JSON.parse(raw); }
    catch (error) { reject(error.message.includes('duplicate') ? error.message : 'Extstream returned malformed JSON.'); }
}

export function validateResponse(raw, kind) {
    const data = parseJson(raw); const field = kind === 'sources' ? 'sources' : 'pending';
    if (!data || Array.isArray(data) || data.format !== `extstream-companion-${kind}` ||
        data.version !== 1 || !Array.isArray(data[field]))
        reject('Extstream returned an unsupported companion response.');
    const seen = new Set();
    for (const row of data[field]) {
        if (!row || typeof row !== 'object' || !validUuid(row.uuid) || seen.has(row.uuid)) reject('Extstream returned an invalid or duplicate UUID.');
        seen.add(row.uuid);
        if (kind === 'sources') {
            const validVersions = (row.installed_version === null || typeof row.installed_version === 'string') &&
                (row.available_version === null || typeof row.available_version === 'string');
            const validState = ['installed', 'registered', 'pending', 'conflict', 'unknown'].includes(row.state);
            if (!validUrl(row.url) || !mode(row.mode) || !validVersions || !validState)
                reject('Extstream returned an invalid source row.');
        } else if (typeof row.version !== 'string') reject('Extstream returned an invalid pending row.');
    }
    return data[field];
}

function freezeDeep(value) { if (value && typeof value === 'object' && !Object.isFrozen(value)) { Object.freeze(value); Object.values(value).forEach(freezeDeep); } return value; }
export function validatePreview(raw, expectedUrl) {
    const data = parseJson(raw);
    if (!data || Array.isArray(data) || Object.keys(data).length !== PREVIEW_FIELDS.length ||
        PREVIEW_FIELDS.some(key => !Object.hasOwn(data, key)))
        reject('Extstream returned an invalid install preview schema.');
    if (data.format !== PREVIEW_FORMAT || data.version !== 1 || !validUrl(data.repository_url) || data.repository_url !== expectedUrl ||
        !validId(data.repository_id) || !validId(data.owner_id) || !validUuid(data.uuid) || typeof data.display_name !== 'string' || data.display_name.length === 0 ||
        typeof data.release_tag !== 'string' || data.release_tag.length === 0 || !validId(data.release_id) || typeof data.asset_name !== 'string' || data.asset_name.length === 0 ||
        !validId(data.asset_id) || typeof data.digest !== 'string' || !/^sha256:[0-9a-f]{64}$/.test(data.digest) || !Number.isInteger(data.gnome_major) || data.gnome_major < 1 ||
        typeof data.registered_only !== 'boolean' || !(data.existing_mode === null || mode(data.existing_mode)) ||
        data.registered_only !== (data.existing_mode !== null) || !Array.isArray(data.available_modes) || data.available_modes.length !== 2 ||
        data.available_modes[0] !== 'notify' || data.available_modes[1] !== 'auto') reject('Extstream returned an invalid install preview.');
    const reviewed = freezeDeep(data);
    reviewedPreviews.add(reviewed);
    return reviewed;
}
export function validateInstallResult(raw, preview, requestedMode) {
    const data = parseJson(raw);
    const fields = ['format', 'version', 'uuid', 'installed_tag', 'mode'];
    if (!data || Array.isArray(data) || Object.keys(data).length !== fields.length || fields.some(key => !Object.hasOwn(data, key)) ||
        data.format !== RESULT_FORMAT || data.version !== 1 || !validUuid(data.uuid) || data.uuid !== preview.uuid ||
        typeof data.installed_tag !== 'string' || data.installed_tag !== preview.release_tag || !mode(data.mode) || data.mode !== requestedMode)
        reject('Extstream returned an invalid or mismatched install result. Installation outcome may be uncertain; inspect with extstream list and extstream doctor.');
    return data;
}

async function writeInput(stream, input) {
    try {
        await new Promise((resolve, rejectPromise) => stream.write_all_async(input, GLib.PRIORITY_DEFAULT, null, (s, result) => {
            try { s.write_all_finish(result); resolve(); } catch (error) { rejectPromise(error); }
        }));
    } finally { try { stream.close(null); } catch (_) {} }
}
async function run(executablePath, argv, externalCancellable, input = null, mutation = false) {
    if (activeOwner !== null) reject('An Extstream operation is already in progress.');
    if (externalCancellable?.is_cancelled()) reject('Extstream command was cancelled.');
    const owner = {};
    activeOwner = owner;
    let child; let cancelled = false; let timedOut = false; let cancelHandler = 0;
    const sources = new Set();
    const addTimeout = (milliseconds, callback) => {
        let id = 0;
        id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, milliseconds, () => {
            sources.delete(id);
            sourceHooks?.removed(id);
            callback();
            return GLib.SOURCE_REMOVE;
        });
        sources.add(id);
        sourceHooks?.created(id);
        return id;
    };
    const removeSource = id => {
        if (id && sources.delete(id)) {
            GLib.Source.remove(id);
            sourceHooks?.removed(id);
        }
    };
    let operationStarted = false;
    let operation;
    let stdoutPipe; let stderrPipe; let stdinPipe;
    const release = () => releaseOwner(owner);
    const validationCancellable = new Gio.Cancellable();
    const ioCancellable = mutation ? null : validationCancellable;
    try {
        if (externalCancellable) cancelHandler = externalCancellable.connect(() => {
            cancelled = true;
            validationCancellable.cancel();
            if (!mutation) child?.force_exit();
        });
        const deadline = new Promise(resolve => addTimeout(deadlineMs, () => {
            timedOut = true;
            validationCancellable.cancel();
            ioCancellable?.cancel();
            if (child && !mutation) child.force_exit();
            else if (child && input) { try { child.get_stdin_pipe().close(null); } catch (_) {} }
            resolve(true);
        }));
        const executablePromise = validateExecutable(executablePath, validationCancellable);
        const validatedExecutable = await Promise.race([
            executablePromise.then(value => ({value})), deadline.then(() => ({timeout: true})),
        ]);
        if (validatedExecutable.timeout) reject('Extstream command timed out after 30 seconds.');
        if (cancelled) reject('Extstream command was cancelled.');
        const executable = validatedExecutable.value;
        const flags = Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE | (input ? Gio.SubprocessFlags.STDIN_PIPE : Gio.SubprocessFlags.NONE);
        child = Gio.Subprocess.new([executable, ...argv], flags);
        stdoutPipe = child.get_stdout_pipe();
        stderrPipe = child.get_stderr_pipe();
        if (input) stdinPipe = child.get_stdin_pipe();
        const stdoutPromise = readBounded(stdoutPipe, ioCancellable);
        const stderrPromise = readBounded(stderrPipe, ioCancellable);
        const waitPromise = new Promise((resolve, rejectPromise) => child.wait_async(null, (proc, result) => { try { proc.wait_finish(result); resolve(); } catch (error) { rejectPromise(error); } }));
        const writes = input ? writeInput(stdinPipe, input) : Promise.resolve();
        operation = (async () => {
            const results = await Promise.allSettled([writes, stdoutPromise, stderrPromise, waitPromise]);
            const stderr = results[2].status === 'fulfilled' ? results[2].value : '';
            if (results[3].status === 'fulfilled' && !child.get_successful()) {
                const diagnosis = cleanError(stderr);
                const error = new Error(diagnosis || 'Extstream command failed.');
                error.definitiveCliDiagnosis = diagnosis.length > 0;
                throw error;
            }
            for (const result of results) if (result.status === 'rejected') throw result.reason;
            const stdout = results[1].value;
            return stdout;
        })();
        operationStarted = true;
        // The slot belongs to the process and all its pipes, even after the caller's deadline.
        operation.then(release, release);
        const outcome = await Promise.race([operation.then(value => ({value}), error => ({error})), deadline.then(() => ({timeout: true}))]);
        if (outcome.timeout) {
            if (mutation) reject('Extstream apply timed out; the installation outcome is uncertain. ' +
                'Do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.');
            reject('Extstream command timed out after 30 seconds.');
        }
        if (outcome.error) throw outcome.error;
        if (cancelled && !mutation) reject('Extstream command was cancelled.');
        return outcome.value;
    } catch (error) {
        if (child && !operationStarted) {
            if (mutation && stdinPipe) { try { stdinPipe.close(null); } catch (_) {} }
            if (!mutation) { try { child.force_exit(); } catch (_) {} }
            const cleanup = [
                stdoutPipe ? readBounded(stdoutPipe, ioCancellable) : Promise.resolve(''),
                stderrPipe ? readBounded(stderrPipe, ioCancellable) : Promise.resolve(''),
                new Promise((resolve, rejectPromise) => child.wait_async(null, (proc, result) => { try { proc.wait_finish(result); resolve(); } catch (waitError) { rejectPromise(waitError); } })),
            ];
            operationStarted = true;
            operation = Promise.allSettled(cleanup);
            operation.then(release, release);
        }
        if (timedOut) {
            const timeout = new Error(mutation && child
                ? 'Extstream apply timed out; the installation outcome is uncertain. Do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.'
                : mutation
                    ? 'Extstream command timed out before launch; no installation change was started.'
                    : 'Extstream command timed out after 30 seconds.');
            timeout.beforeLaunch = child === undefined;
            throw timeout;
        }
        if (cancelled) {
            const cancellation = new Error('Extstream command was cancelled.');
            cancellation.beforeLaunch = child === undefined;
            throw cancellation;
        }
        const cleaned = new Error(cleanError(error.message ?? error));
        if (error.definitiveCliDiagnosis) cleaned.definitiveCliDiagnosis = true;
        if (error.beforeLaunch) cleaned.beforeLaunch = true;
        throw cleaned;
    } finally {
        if (cancelHandler) externalCancellable.disconnect(cancelHandler);
        for (const id of sources) GLib.Source.remove(id);
        for (const id of sources) sourceHooks?.removed(id);
        sources.clear();
        if (!operationStarted) release();
        else if (!mutation && (cancelled || timedOut)) {
            // Reads are terminated on timeout/cancel. Give wait and both cancelled
            // pipe reads a short chance to settle before returning to the caller.
            let graceId = 0;
            await Promise.race([operation.catch(() => {}), new Promise(resolve => {
                graceId = addTimeout(100, resolve);
            })]);
            removeSource(graceId);
        }
    }
}
export async function readView(executablePath, kind, externalCancellable = null) {
    if (!['sources', 'pending'].includes(kind)) reject('Unsupported Extstream read operation.');
    return validateResponse(await run(executablePath, [kind, '--json'], externalCancellable), kind);
}
export async function previewInstall(executablePath, canonicalUrl, externalCancellable = null) {
    if (!validUrl(canonicalUrl)) reject('Repository URL must be a canonical GitHub URL.');
    return validatePreview(await run(executablePath, ['install', canonicalUrl, '--preview-json'], externalCancellable), canonicalUrl);
}
export async function applyInstall(executablePath, preview, requestedMode, externalCancellable = null) {
    if (!mode(requestedMode)) reject('Choose notify or auto explicitly before installing.');
    if (externalCancellable?.is_cancelled()) reject('Extstream command was cancelled.');
    if (!preview || !reviewedPreviews.has(preview) || !Object.isFrozen(preview) ||
        !Object.isFrozen(preview.available_modes) || !PREVIEW_FIELDS.every(key => Object.hasOwn(preview, key)))
        reject('Install preview must be the immutable validated preview returned by previewInstall.');
    const validated = validatePreview(JSON.stringify(preview), preview.repository_url);
    if (!validated.available_modes.includes(requestedMode)) reject('Requested install mode is not available in the preview.');
    const input = new TextEncoder().encode(`${JSON.stringify(validated)}\n`);
    if (input.length > MAX_BYTES) reject('Install preview exceeds the 256 KiB limit.');
    try {
        const stdout = await run(executablePath, ['install', validated.repository_url, '--apply-json', requestedMode], externalCancellable, input, true);
        return validateInstallResult(stdout, validated, requestedMode);
    } catch (error) {
        if (error.definitiveCliDiagnosis || error.beforeLaunch) throw error;
        throw new Error(`${cleanError(error.message ?? error)} Installation outcome may be uncertain; ` +
            'do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.');
    }
}

function sha256Digest(value) { return typeof value === 'string' && /^sha256:[0-9a-f]{64}$/.test(value); }

export function validateSourceActionPreview(raw, expectedUuid, expectedAction) {
    const data = parseJson(raw);
    if (!data || Array.isArray(data) || Object.keys(data).length !== SOURCE_ACTION_PREVIEW_FIELDS.length || SOURCE_ACTION_PREVIEW_FIELDS.some(key => !Object.hasOwn(data, key)))
        reject('Extstream returned an invalid source action preview schema.');
    if (data.format !== SOURCE_ACTION_PREVIEW_FORMAT || data.version !== 1 || !validUuid(expectedUuid) || data.uuid !== expectedUuid ||
        !SOURCE_ACTIONS.includes(expectedAction) || data.action !== expectedAction || !validUrl(data.repository_url) ||
        !validId(data.repository_id) || !validId(data.owner_id) || typeof data.release_tag !== 'string' || data.release_tag.length === 0 ||
        !validId(data.release_id) || !validId(data.asset_id) || !sha256Digest(data.digest) || !mode(data.current_mode) ||
        typeof data.verified_baseline !== 'boolean' || typeof data.pending !== 'boolean' || typeof data.has_previous !== 'boolean' ||
        !Array.isArray(data.restrictions) || data.restrictions.some(item => typeof item !== 'string') ||
        typeof data.warning !== 'string' || !sha256Digest(data.state_binding))
        reject('Extstream returned an invalid source action preview.');
    const reviewed = freezeDeep(data);
    reviewedSourceActions.add(reviewed);
    return reviewed;
}

function validateSourceActionResult(raw, preview) {
    const data = parseJson(raw);
    const fields = ['format', 'version', 'uuid', 'action'];
    if (!data || Array.isArray(data) || Object.keys(data).length !== fields.length || fields.some(key => !Object.hasOwn(data, key)) ||
        data.format !== SOURCE_ACTION_RESULT_FORMAT || data.version !== 1 || data.uuid !== preview.uuid || data.action !== preview.action)
        reject('Extstream returned an invalid or mismatched source action result. Source state may be uncertain; inspect with extstream list and extstream doctor.');
    return data;
}

export async function previewSourceAction(executablePath, uuid, action, externalCancellable = null) {
    if (!validUuid(uuid) || !SOURCE_ACTIONS.includes(action)) reject('Source action requires a valid UUID and notify, auto, or remove.');
    if (externalCancellable?.is_cancelled()) reject('Extstream command was cancelled.');
    return validateSourceActionPreview(await run(executablePath, ['source-action', uuid, action, '--preview-json'], externalCancellable), uuid, action);
}

export async function applySourceAction(executablePath, preview, externalCancellable = null) {
    if (!preview || !reviewedSourceActions.has(preview) || !Object.isFrozen(preview) || !Object.isFrozen(preview.restrictions) ||
        !SOURCE_ACTION_PREVIEW_FIELDS.every(key => Object.hasOwn(preview, key)))
        reject('Source action preview must be the immutable validated preview returned by previewSourceAction.');
    if (externalCancellable?.is_cancelled()) reject('Extstream command was cancelled.');
    const validated = validateSourceActionPreview(JSON.stringify(preview), preview.uuid, preview.action);
    if (validated.restrictions.length > 0)
        reject(`Extstream restricts this source action: ${validated.restrictions.map(cleanError).join('; ')}. Review the source again after resolving the restriction.`);
    const input = new TextEncoder().encode(`${JSON.stringify(validated)}\n`);
    if (input.length > MAX_BYTES) reject('Source action preview exceeds the 256 KiB limit.');
    try {
        const stdout = await run(executablePath, ['source-action', validated.uuid, validated.action, '--apply-json'], externalCancellable, input, true);
        return validateSourceActionResult(stdout, validated);
    } catch (error) {
        if (error.definitiveCliDiagnosis || error.beforeLaunch) throw error;
        throw new Error(`${cleanError(error.message ?? error)} Source action outcome may be uncertain; ` +
            'do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.');
    }
}

export function _setDeadlineForTests(value) {
    if (!Number.isInteger(value) || value < 1) reject('Invalid test deadline.');
    deadlineMs = value;
}

// Private module-local fixture seam used only by test-client.js. It can replace metadata
// queries and observe GLib source ownership; production callers never receive hook state.
// Tests reset it after each case so trusted-path validation remains the production path.
export function _setClientTestHooks({query = null, sources = null} = {}) {
    metadataQuery = query ?? queryMetadata;
    sourceHooks = sources;
}

export function _testStaleOwnerRelease() {
    if (activeOwner !== null) reject('Cannot run owner regression while an operation is active.');
    const oldOwner = {};
    const currentOwner = {};
    activeOwner = oldOwner;
    activeOwner = currentOwner;
    releaseOwner(oldOwner);
    const preserved = activeOwner === currentOwner;
    releaseOwner(currentOwner);
    return preserved && activeOwner === null;
}
