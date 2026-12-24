import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

const MAX_BYTES = 256 * 1024;
const DEADLINE_MS = 30_000;
const URL = /^https:\/\/github\.com\/([^/]+)\/([^/]+)$/;
const PREVIEW_FORMAT = 'extstream-companion-install-preview';
const RESULT_FORMAT = 'extstream-companion-install-result';
const PREVIEW_FIELDS = ['format', 'version', 'repository_url', 'repository_id', 'owner_id', 'uuid', 'display_name', 'release_tag', 'release_id', 'asset_name', 'asset_id', 'digest', 'gnome_major', 'registered_only', 'existing_mode', 'available_modes'];
let active = false;
const reviewedPreviews = new WeakSet();
let deadlineMs = DEADLINE_MS;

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
        /^[A-Za-z0-9-]+$/.test(owner) && repository.length >= 1 && repository.length <= 100 && repository !== '.' &&
        repository !== '..' && !repository.toLowerCase().endsWith('.git') && /^[A-Za-z0-9_.-]+$/.test(repository);
}
function reject(message) { throw new Error(message); }
function mode(value) { return value === 'notify' || value === 'auto'; }
function validId(value) { return typeof value === 'string' && /^(0|[1-9][0-9]*)$/.test(value) && BigInt(value) > 0n && BigInt(value) <= 18446744073709551615n; }

export function validateExecutable(path) {
    if (typeof path !== 'string' || !GLib.path_is_absolute(path)) reject('Extstream setup has not selected a trusted executable. Run extstream setup.');
    if (GLib.canonicalize_filename(path, null) !== path || path.includes('//')) reject('Configured Extstream executable path is not canonical. Run extstream setup again.');
    const uid = new Gio.Credentials().get_unix_user();
    const parts = path.split('/').filter(Boolean);
    if (parts.length === 0) reject('Configured Extstream executable is not a regular executable. Run setup again.');
    let file = Gio.File.new_for_path('/');
    for (let i = 0; i < parts.length; i++) {
        file = file.get_child(parts[i]);
        let info;
        try { info = file.query_info('standard::type,standard::is-symlink,unix::uid,unix::mode', Gio.FileQueryInfoFlags.NOFOLLOW_SYMLINKS, null); }
        catch (_) { reject('Configured Extstream executable is missing or inaccessible. Run extstream setup again.'); }
        if (!info.has_attribute('unix::uid') || !info.has_attribute('unix::mode')) reject('Configured Extstream executable path has incomplete file metadata. Run setup again.');
        const permissions = info.get_attribute_uint32('unix::mode');
        if (info.get_is_symlink() || ![uid, 0].includes(info.get_attribute_uint32('unix::uid')) || (permissions & 0o022) !== 0) reject('Configured Extstream executable path has unsafe ownership or permissions. Run setup again.');
        if (i + 1 < parts.length && info.get_file_type() !== Gio.FileType.DIRECTORY) reject('A component of the configured Extstream path is not a directory.');
        if (i + 1 === parts.length && (info.get_file_type() !== Gio.FileType.REGULAR || (permissions & 0o111) === 0)) reject('Configured Extstream executable is not a regular executable. Run setup again.');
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
        } else if (text[i] === '[') { i++; ws(); if (text[i] === ']') { i++; return; } while (true) { value(); ws(); if (text[i] === ']') { i++; return; } if (text[i++] !== ',') reject('Extstream returned malformed JSON.'); } }
        else if (text[i] === '"') string();
        else { const start = i; while (i < text.length && !/[\s,}\]]/.test(text[i])) i++; if (start === i) reject('Extstream returned malformed JSON.'); }
    };
    value(); ws(); if (i !== text.length) reject('Extstream returned malformed JSON.');
}
function parseJson(raw) { try { assertNoDuplicateKeys(raw); return JSON.parse(raw); } catch (error) { reject(error.message.includes('duplicate') ? error.message : 'Extstream returned malformed JSON.'); } }

export function validateResponse(raw, kind) {
    const data = parseJson(raw); const field = kind === 'sources' ? 'sources' : 'pending';
    if (!data || Array.isArray(data) || data.format !== `extstream-companion-${kind}` || data.version !== 1 || !Array.isArray(data[field])) reject('Extstream returned an unsupported companion response.');
    const seen = new Set();
    for (const row of data[field]) {
        if (!row || typeof row !== 'object' || !validUuid(row.uuid) || seen.has(row.uuid)) reject('Extstream returned an invalid or duplicate UUID.');
        seen.add(row.uuid);
        if (kind === 'sources') {
            if (!validUrl(row.url) || !mode(row.mode) || !(row.installed_version === null || typeof row.installed_version === 'string') || !(row.available_version === null || typeof row.available_version === 'string') || !['installed', 'registered', 'pending', 'conflict', 'unknown'].includes(row.state)) reject('Extstream returned an invalid source row.');
        } else if (typeof row.version !== 'string') reject('Extstream returned an invalid pending row.');
    }
    return data[field];
}

function freezeDeep(value) { if (value && typeof value === 'object' && !Object.isFrozen(value)) { Object.freeze(value); Object.values(value).forEach(freezeDeep); } return value; }
export function validatePreview(raw, expectedUrl) {
    const data = parseJson(raw);
    if (!data || Array.isArray(data) || Object.keys(data).length !== PREVIEW_FIELDS.length || PREVIEW_FIELDS.some(key => !Object.hasOwn(data, key))) reject('Extstream returned an invalid install preview schema.');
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
    if (active) reject('An Extstream operation is already in progress.');
    if (!mutation && externalCancellable?.is_cancelled()) reject('Extstream command was cancelled.');
    active = true;
    let child; let timeoutId = 0; let cancelled = false; let cancelHandler = 0;
    const ioCancellable = mutation ? null : new Gio.Cancellable();
    try {
        const executable = validateExecutable(executablePath);
        const flags = Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE | (input ? Gio.SubprocessFlags.STDIN_PIPE : Gio.SubprocessFlags.NONE);
        child = Gio.Subprocess.new([executable, ...argv], flags);
        if (!mutation && externalCancellable) cancelHandler = externalCancellable.connect(() => {
            cancelled = true;
            child.force_exit(); ioCancellable.cancel();
        });
        const stdoutPromise = readBounded(child.get_stdout_pipe(), ioCancellable);
        const stderrPromise = readBounded(child.get_stderr_pipe(), ioCancellable);
        const waitPromise = new Promise((resolve, rejectPromise) => child.wait_async(null, (proc, result) => { try { proc.wait_finish(result); resolve(); } catch (error) { rejectPromise(error); } }));
        const writes = input ? writeInput(child.get_stdin_pipe(), input) : Promise.resolve();
        const operation = (async () => {
            const results = await Promise.allSettled([writes, stdoutPromise, stderrPromise, waitPromise]);
            for (const result of results) if (result.status === 'rejected') throw result.reason;
            const [, stdout, stderr] = results.map(result => result.value);
            if (!child.get_successful()) reject(cleanError(stderr) || 'Extstream command failed.');
            return stdout;
        })();
        // The slot belongs to the process and all its pipes, even after the caller's deadline.
        operation.then(() => { active = false; }, () => { active = false; });
        const deadline = new Promise(resolve => { timeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, deadlineMs, () => {
            timeoutId = 0;
            if (!mutation) { child.force_exit(); ioCancellable.cancel(); }
            else if (input) { try { child.get_stdin_pipe().close(null); } catch (_) {} }
            resolve(true); return GLib.SOURCE_REMOVE;
        }); });
        const outcome = await Promise.race([operation.then(value => ({value}), error => ({error})), deadline.then(() => ({timeout: true}))]);
        if (outcome.timeout) {
            if (mutation) reject('Extstream apply timed out; the installation outcome is uncertain. Do not retry automatically. Inspect with extstream list and extstream doctor.');
            reject('Extstream command timed out after 30 seconds.');
        }
        if (outcome.error) throw outcome.error;
        if (cancelled && !mutation) reject('Extstream command was cancelled.');
        return outcome.value;
    } catch (error) {
        if (cancelled && !mutation) reject('Extstream command was cancelled.');
        reject(cleanError(error.message ?? error));
    } finally {
        if (timeoutId) GLib.Source.remove(timeoutId);
        if (cancelHandler) externalCancellable.disconnect(cancelHandler);
        if (!mutation || !child) active = false;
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
    if (!preview || !reviewedPreviews.has(preview) || !Object.isFrozen(preview) || !Object.isFrozen(preview.available_modes) || !PREVIEW_FIELDS.every(key => Object.hasOwn(preview, key))) reject('Install preview must be the immutable validated preview returned by previewInstall.');
    const validated = validatePreview(JSON.stringify(preview), preview.repository_url);
    if (!validated.available_modes.includes(requestedMode)) reject('Requested install mode is not available in the preview.');
    const input = new TextEncoder().encode(`${JSON.stringify(validated)}\n`);
    if (input.length > MAX_BYTES) reject('Install preview exceeds the 256 KiB limit.');
    const stdout = await run(executablePath, ['install', validated.repository_url, '--apply-json', requestedMode], externalCancellable, input, true);
    return validateInstallResult(stdout, validated, requestedMode);
}

export function _setDeadlineForTests(value) {
    if (!Number.isInteger(value) || value < 1) reject('Invalid test deadline.');
    deadlineMs = value;
}
