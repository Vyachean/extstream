import {desktopEntry, parseInstallUri} from '../companion/install-link.js';
import {canonicalRepository, installUri} from '../prototype/install/bridge.js';

function check(condition, message) {
    if (!condition) throw new Error(message);
}

const accepted = [
    ['extstream://install/owner/repository', 'https://github.com/owner/repository'],
    ['extstream://install/a1/repo.name_2', 'https://github.com/a1/repo.name_2'],
];
for (const [uri, expected] of accepted)
    check(parseInstallUri(uri) === expected, `valid URI did not canonicalize: ${uri}`);

const rejected = [
    'https://github.com/owner/repository', 'extstream://other/owner/repository',
    'extstream://install/Owner/repository', 'extstream://install/owner/repository?x=1',
    'extstream://install/owner/repository#fragment', 'extstream://user@install/owner/repository',
    'extstream://install:44/owner/repository', 'extstream://install/owner/%2e%2e',
    'extstream://install/owner/repo/extra', 'extstream://install/owner/../repo',
    'extstream://install/-owner/repo', 'extstream://install/owner/repo.git',
    `extstream://install/owner/${'r'.repeat(500)}`, 'extstream://install/owner/repo --help',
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
for (const path of ['relative/extstream', '/tmp/extstream\nExec=/bin/sh', '/tmp/extstream%u', '/tmp/../tmp/extstream']) {
    let refused = false;
    try { desktopEntry(path); } catch { refused = true; }
    check(refused, `unsafe launcher path was accepted: ${JSON.stringify(path)}`);
}
check(canonicalRepository('vyachean/extstream') === 'vyachean/extstream' &&
    installUri('vyachean/extstream') === 'extstream://install/vyachean/extstream',
    'bridge did not display and encode a valid repository');
for (const value of ['<img src=x>', 'Owner/repo', 'owner/repo.git', 'owner/../repo',
    'owner/repo?x=1', 'owner/repo#x', 'owner/repo/extra', 'owner/' + 'r'.repeat(101),
    'a'.repeat(40) + '/repo', 'owner/repo --help']) {
    check(canonicalRepository(value) === null && installUri(value) === null,
        `bridge accepted unsafe repository text: ${value}`);
}
print('Extstream install-link URI and desktop-entry checks passed.');
