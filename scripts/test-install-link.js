import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {desktopEntry, parseInstallUri} from '../companion/install-link.js';
import {canonicalRepository, installUri} from '../prototype/install/bridge.js';
import {optionalSnapshot} from './gnome-companion-source-scenario.js';

function check(condition, message) {
    if (!condition) throw new Error(message);
}

const accepted = [
    ['extstream://install/github/owner/repository', 'https://github.com/owner/repository'],
    ['extstream://install/github/a1/repo.name_2', 'https://github.com/a1/repo.name_2'],
    ['extstream://install/github/OWNER/REPOSITORY', 'https://github.com/owner/repository'],
];
for (const [uri, expected] of accepted)
    check(parseInstallUri(uri) === expected, `valid URI did not canonicalize: ${uri}`);

const rejected = [
    'https://github.com/owner/repository', 'extstream://other/owner/repository',
    'extstream://install/github/owner/repository?x=1',
    'extstream://install/github/owner/repository#fragment', 'extstream://user@install/github/owner/repository',
    'extstream://install:44/github/owner/repository', 'extstream://install/github/owner/%2e%2e',
    'extstream://install/github/owner/repo/extra', 'extstream://install/github/owner/../repo',
    'extstream://install/github/-owner/repo', 'extstream://install/github/owner/repo.git',
    'extstream://install/github/Kelvin/repository',
    `extstream://install/github/owner/${'r'.repeat(500)}`, 'extstream://install/github/owner/repo --help',
    'extstream://install/owner/repository',
];
for (const uri of rejected) {
    let refused = false;
    try { parseInstallUri(uri); } catch { refused = true; }
    check(refused, `hostile URI was accepted: ${uri}`);
}

const entry = desktopEntry('/home/test/.local/bin/extstream');
check(entry.includes('Exec="/home/test/.local/bin/extstream" %u\n'),
    'desktop entry does not provide one URI argument to the absolute launcher');
check(entry.includes('MimeType=x-scheme-handler/extstream;\n') && !entry.includes('%U'),
    'desktop entry registered an unexpected handler or multiple-URI placeholder');
for (const path of ['relative/extstream', '/tmp/extstream\nExec=/bin/sh', '/tmp/extstream%u', '/tmp/extstream$bad', '/tmp/extstream\"bad', '/tmp/extstream\\bad', "/tmp/extstream'bad", '/tmp/extstream`bad', '/tmp/../tmp/extstream']) {
    let refused = false;
    try { desktopEntry(path); } catch { refused = true; }
    check(refused, `unsafe launcher path was accepted: ${JSON.stringify(path)}`);
}
check(canonicalRepository('Vyachean/Extstream') === 'vyachean/extstream' &&
    installUri('vyachean/extstream') === 'extstream://install/github/vyachean/extstream',
    'bridge did not display and encode a valid repository');
for (const value of ['<img src=x>', 'owner/repo.git', 'owner/../repo',
    'owner/repo?x=1', 'owner/repo#x', 'owner/repo/extra', 'owner/' + 'r'.repeat(101),
    'a'.repeat(40) + '/repo', 'owner/repo --help']) {
    check(canonicalRepository(value) === null && installUri(value) === null,
        `bridge accepted unsafe repository text: ${value}`);
}
const tempDir = GLib.dir_make_tmp('extstream-desktop-test-XXXXXX');
const specialLauncher = GLib.build_filenamev([tempDir, 'extstream launcher']);
const desktopPath = GLib.build_filenamev([tempDir, 'extstream.desktop']);
const launchedArgvPath = GLib.build_filenamev([tempDir, 'launcher-argv']);
GLib.file_set_contents(specialLauncher, `#!/bin/sh\nprintf '%s\\n' \"$#\" \"$@\" > ${launchedArgvPath}\n`);
check(optionalSnapshot(specialLauncher).exists, 'shared optional snapshot helper missed an existing fixture file');
check(JSON.stringify(optionalSnapshot(GLib.build_filenamev([tempDir, 'missing']))) ===
    JSON.stringify({exists: false, value: ''}), 'shared optional snapshot helper missed a missing fixture file');
check(GLib.compute_checksum_for_data(GLib.ChecksumType.SHA256, new TextEncoder().encode('test')).length === 64,
    'GJS SHA-256 helper did not produce a digest');
Gio.File.new_for_path(specialLauncher).set_attribute_uint32('unix::mode', 0o755, Gio.FileQueryInfoFlags.NONE, null);
GLib.file_set_contents(desktopPath, desktopEntry(specialLauncher));
// Fedora 45's GJS exposes this working compatibility API; the migration
// warning from Gio.DesktopAppInfo is harmless for this test-only smoke.
const desktopInfo = Gio.DesktopAppInfo.new_from_filename(desktopPath);
check(desktopInfo !== null && desktopInfo.get_commandline() === `\"${specialLauncher}\" %u`,
    'GIO did not load the generated one-URI desktop command');
const launchUri = 'extstream://install/github/owner/repository';
check(desktopInfo.launch_uris([launchUri], null), 'GIO could not launch the desktop entry');
for (let attempt = 0; attempt < 100 && !GLib.file_test(launchedArgvPath, GLib.FileTest.EXISTS); attempt++)
    GLib.usleep(10_000);
const [argvOk, launchedArgv] = GLib.file_get_contents(launchedArgvPath);
check(argvOk && new TextDecoder().decode(launchedArgv) === `1\n${launchUri}\n`,
    `GIO desktop Exec did not pass one unmodified URI argument: ${argvOk ? new TextDecoder().decode(launchedArgv) : 'no launch record'}`);
GLib.unlink(launchedArgvPath);
GLib.unlink(desktopPath);
GLib.unlink(specialLauncher);
GLib.rmdir(tempDir);
if (ARGV.length === 3 && ARGV[0] === '--write-desktop') {
    GLib.file_set_contents(ARGV[1], desktopEntry(ARGV[2]));
} else {
    check(ARGV.length === 0, 'unexpected desktop-entry test arguments');
}
print('Extstream install-link URI and desktop-entry checks passed.');
