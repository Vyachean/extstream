import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import { reject } from './client-json.js';

export type MetadataQuery = (
    file: Gio.File,
    cancellable: Gio.Cancellable | null,
) => Promise<Gio.FileInfo>;
const GROUP_WRITE_BIT = 0o020;
const OTHER_WRITE_BIT = 0o002;
const OWNER_EXECUTE_BIT = 0o100;
const GROUP_EXECUTE_BIT = 0o010;
const OTHER_EXECUTE_BIT = 0o001;
const PERMISSION_BIT_RADIX = 2;

export function queryMetadata(
    file: Gio.File,
    cancellable: Gio.Cancellable | null,
): Promise<Gio.FileInfo> {
    return new Promise((resolve, rejectPromise) => {
        file.query_info_async(
            'standard::type,standard::is-symlink,unix::uid,unix::mode',
            Gio.FileQueryInfoFlags.NOFOLLOW_SYMLINKS,
            GLib.PRIORITY_DEFAULT,
            cancellable,
            (source, result) => {
                try {
                    if (source === null) {
                        throw new Error('File metadata callback has no source.');
                    }
                    resolve(source.query_info_finish(result));
                } catch (error: unknown) {
                    rejectPromise(error instanceof Error ? error : new Error(String(error)));
                }
            },
        );
    });
}

async function queryComponent(
    file: Gio.File,
    cancellable: Gio.Cancellable | null,
    metadata: MetadataQuery,
): Promise<Gio.FileInfo> {
    try {
        const info = await metadata(file, cancellable);
        return info;
    } catch (error: unknown) {
        if (cancellable !== null && cancellable.is_cancelled()) {
            throw error;
        }
        return reject(
            'Configured Extstream executable is missing or inaccessible. ' +
                'If Extstream was just upgraded, sign out and back in normally for the login refresh; ' +
                'otherwise run `extstream refresh-companion` from the current trusted launcher.',
        );
    }
}

function hasPermissionBit(permissions: number, bit: number): boolean {
    return Math.floor(permissions / bit) % PERMISSION_BIT_RADIX === 1;
}

function hasAnyExecutePermission(permissions: number): boolean {
    return (
        hasPermissionBit(permissions, OWNER_EXECUTE_BIT) ||
        hasPermissionBit(permissions, GROUP_EXECUTE_BIT) ||
        hasPermissionBit(permissions, OTHER_EXECUTE_BIT)
    );
}

function checkComponent(info: Gio.FileInfo, uid: number, executable: boolean): void {
    if (!info.has_attribute('unix::uid') || !info.has_attribute('unix::mode')) {
        reject(
            'Configured Extstream executable path has incomplete file metadata; refusing to run it.',
        );
    }
    const permissions = info.get_attribute_uint32('unix::mode');
    if (
        info.get_is_symlink() ||
        ![uid, 0].includes(info.get_attribute_uint32('unix::uid')) ||
        hasPermissionBit(permissions, GROUP_WRITE_BIT) ||
        hasPermissionBit(permissions, OTHER_WRITE_BIT)
    ) {
        reject(
            'Configured Extstream executable path has unsafe ownership or permissions; ' +
                'refusing to run it. Resolve the installation trust issue before retrying.',
        );
    }
    if (!executable && info.get_file_type() !== Gio.FileType.DIRECTORY) {
        reject('A component of the configured Extstream path is not a directory.');
    }
    if (
        executable &&
        (info.get_file_type() !== Gio.FileType.REGULAR || !hasAnyExecutePermission(permissions))
    ) {
        reject('Configured Extstream executable is not a regular executable; refusing to run it.');
    }
}

async function checkPathComponent(
    parent: Gio.File,
    parts: string[],
    index: number,
    uid: number,
    cancellable: Gio.Cancellable | null,
    metadata: MetadataQuery,
    path: string,
): Promise<string> {
    const part = parts[index];
    if (part === undefined) {
        return path;
    }
    const file = parent.get_child(part);
    const info = await queryComponent(file, cancellable, metadata);
    checkComponent(info, uid, index === parts.length - 1);
    return checkPathComponent(file, parts, index + 1, uid, cancellable, metadata, path);
}

export function validateExecutable(
    path: string,
    cancellable: Gio.Cancellable | null,
    metadata: MetadataQuery = queryMetadata,
): Promise<string> {
    if (!GLib.path_is_absolute(path)) {
        reject('Extstream setup has not selected a trusted executable. Run extstream setup.');
    }
    if (GLib.canonicalize_filename(path, null) !== path || path.includes('//')) {
        reject(
            'Configured Extstream executable path is not canonical; refusing to run it. ' +
                'Resolve the trusted installation path, then sign out and back in normally to refresh the companion.',
        );
    }
    const uid = new Gio.Credentials().get_unix_user();
    const parts = path.split('/').filter(Boolean);
    if (parts.length === 0) {
        reject('Configured Extstream executable is not a regular executable; refusing to run it.');
    }
    return checkPathComponent(
        Gio.File.new_for_path('/'),
        parts,
        0,
        uid,
        cancellable,
        metadata,
        path,
    );
}
