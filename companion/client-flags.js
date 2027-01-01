import Gio from 'gi://Gio';
const GROUP_WRITE = 0o020;
const OTHER_WRITE = 0o002;
const EXECUTE_MASK = 0o111;
export function subprocessPipeFlags(withStdin) {
    return (Gio.SubprocessFlags.STDOUT_PIPE |
        Gio.SubprocessFlags.STDERR_PIPE |
        (withStdin ? Gio.SubprocessFlags.STDIN_PIPE : Gio.SubprocessFlags.NONE));
}
export function hasUnsafeWritePermissions(permissions) {
    return (permissions & (GROUP_WRITE | OTHER_WRITE)) !== 0;
}
export function hasAnyExecutePermission(permissions) {
    return (permissions & EXECUTE_MASK) !== 0;
}
