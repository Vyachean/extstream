import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

const MAX_BYTES = 256 * 1024;
const DEADLINE_MS = 30_000;
const UUID = /^[A-Za-z0-9][A-Za-z0-9._-]*@[A-Za-z0-9][A-Za-z0-9._-]*(?:\.[A-Za-z0-9][A-Za-z0-9._-]*)*$/;
const URL = /^https:\/\/github\.com\/[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})\/[A-Za-z0-9_.-]+$/;
let active = false;

function reject(message) { throw new Error(message); }

export function validateExecutable(path) {
    if (typeof path !== 'string' || !GLib.path_is_absolute(path))
        reject('Extstream setup has not selected a trusted executable. Run extstream setup.');
    if (GLib.canonicalize_filename(path, null) !== path || path.includes('//'))
        reject('Configured Extstream executable path is not canonical. Run extstream setup again.');
    const uid = new Gio.Credentials().get_unix_user();
    const parts = path.split('/').filter(Boolean);
    let file = Gio.File.new_for_path('/');
    for (let i = 0; i < parts.length; i++) {
        file = file.get_child(parts[i]);
        let info;
        try {
            info = file.query_info('standard::type,standard::is-symlink,unix::uid,unix::mode',
                Gio.FileQueryInfoFlags.NOFOLLOW_SYMLINKS, null);
        } catch (_) { reject('Configured Extstream executable is missing or inaccessible. Run extstream setup again.'); }
        const mode = info.get_attribute_uint32('unix::mode');
        const owner = info.get_attribute_uint32('unix::uid');
        if (info.get_is_symlink() || (owner !== uid && owner !== 0) || (mode & 0o022) !== 0)
            reject('Configured Extstream executable path has unsafe ownership or permissions. Run setup again.');
        if (i + 1 < parts.length && info.get_file_type() !== Gio.FileType.DIRECTORY)
            reject('A component of the configured Extstream path is not a directory.');
        if (i + 1 === parts.length &&
            (info.get_file_type() !== Gio.FileType.REGULAR || (mode & 0o111) === 0))
            reject('Configured Extstream executable is not a regular executable. Run setup again.');
    }
    return path;
}

async function readBounded(stream, cancellable) {
    const chunks = [];
    let size = 0;
    while (true) {
        const bytes = await new Promise((resolve, rejectPromise) =>
            stream.read_bytes_async(8192, GLib.PRIORITY_DEFAULT, cancellable, (s, result) => {
                try { resolve(s.read_bytes_finish(result)); } catch (error) { rejectPromise(error); }
            }));
        const data = bytes.get_data();
        if (data.length === 0) break;
        size += data.length;
        if (size > MAX_BYTES) reject('Extstream output exceeded the 256 KiB limit.');
        chunks.push(new Uint8Array(data));
    }
    const merged = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) { merged.set(chunk, offset); offset += chunk.length; }
    return new TextDecoder('utf-8', {fatal: true}).decode(merged);
}

function cleanError(text) {
    return String(text).replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ').replace(/\s+/g, ' ').slice(0, 4096).trim();
}

export function validateResponse(raw, kind) {
    let data;
    try { data = JSON.parse(raw); } catch (_) { reject('Extstream returned malformed JSON.'); }
    const field = kind === 'sources' ? 'sources' : 'pending';
    if (!data || Array.isArray(data) || data.format !== `extstream-companion-${kind}` ||
        data.version !== 1 || !Array.isArray(data[field]))
        reject('Extstream returned an unsupported companion response.');
    const seen = new Set();
    for (const row of data[field]) {
        if (!row || typeof row !== 'object' || typeof row.uuid !== 'string' || !UUID.test(row.uuid) || seen.has(row.uuid))
            reject('Extstream returned an invalid or duplicate UUID.');
        seen.add(row.uuid);
        if (kind === 'sources') {
            if (typeof row.url !== 'string' || !URL.test(row.url) || !['notify', 'auto'].includes(row.mode) ||
                !(row.installed_version === null || typeof row.installed_version === 'string') ||
                !(row.available_version === null || typeof row.available_version === 'string') ||
                !['installed', 'registered', 'pending', 'conflict', 'unknown'].includes(row.state))
                reject('Extstream returned an invalid source row.');
        } else if (typeof row.version !== 'string') reject('Extstream returned an invalid pending row.');
    }
    return data[field];
}

export async function readView(executablePath, kind, externalCancellable = null) {
    if (!['sources', 'pending'].includes(kind)) throw new Error('Unsupported Extstream read operation.');
    if (active) throw new Error('An Extstream read is already in progress.');
    active = true;
    const cancellable = externalCancellable ?? new Gio.Cancellable();
    let child;
    let timeoutId = 0;
    let timedOut = false;
    try {
        const executable = validateExecutable(executablePath);
        child = Gio.Subprocess.new([executable, kind, '--json'], Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE);
        const timer = new Promise((_, rejectPromise) => {
            timeoutId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, DEADLINE_MS, () => {
                timedOut = true;
                cancellable.cancel();
                child.force_exit();
                rejectPromise(new Error('Extstream command timed out after 30 seconds.'));
                return GLib.SOURCE_REMOVE;
            });
        });
        const read = Promise.all([readBounded(child.get_stdout_pipe(), cancellable), readBounded(child.get_stderr_pipe(), cancellable)]);
        const [stdout, stderr] = await Promise.race([read, timer]);
        await new Promise((resolve, rejectPromise) => child.wait_async(null, (proc, result) => {
            try { proc.wait_finish(result); resolve(); } catch (error) { rejectPromise(error); }
        }));
        if (!child.get_successful()) reject(cleanError(stderr) || 'Extstream command failed.');
        return validateResponse(stdout, kind);
    } catch (error) {
        if (child) {
            child.force_exit();
            try { await new Promise(resolve => child.wait_async(null, () => resolve())); } catch (_) {}
        }
        if (timedOut) throw new Error('Extstream command timed out after 30 seconds.');
        if (cancellable.is_cancelled()) throw new Error('Extstream command was cancelled.');
        throw new Error(cleanError(error.message ?? error));
    } finally {
        if (timeoutId) GLib.Source.remove(timeoutId);
        active = false;
    }
}
