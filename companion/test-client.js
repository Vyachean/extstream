import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {createClient, validatePreview, validateResponse, validateSourceActionPreview} from './client.js';
import {clearNotificationError, clearPollError, clearResolvedNotificationErrors, eligibleNotifications, shouldReportNotificationError, shouldReportPollError} from './poll.js';
import {sourceSummary, sourceTechnicalDetails, sourceTitle} from './client.js';
import {hasAnyExecutePermission, hasUnsafeWritePermissions, subprocessPipeFlags} from './client-flags.js';

function assert(condition, message) { if (!condition) throw new Error(message); }
function rejected(fn, fragment) {
    try { fn(); } catch (error) { assert(String(error).includes(fragment), `Unexpected error: ${error}`); return; }
    throw new Error(`Expected rejection containing ${fragment}`);
}
async function rejectedAsync(fn, fragment) {
    try { await fn(); } catch (error) { assert(String(error).includes(fragment), `Unexpected error: ${error}`); return; }
    throw new Error(`Expected rejection containing ${fragment}`);
}
let deadlineMs = 30_000;
let client = createClient();
function configureClient(options = {}) { client = createClient({deadlineMs, ...options}); }
const reportedPollErrors = new Set();
assert(shouldReportPollError(reportedPollErrors, new Error('unavailable'), 'read:pending'),
    'new poll error was not reported');
assert(!shouldReportPollError(reportedPollErrors, new Error('unavailable'), 'read:pending') &&
    !shouldReportPollError(reportedPollErrors, new Error('unavailable'), 'read:pending'),
    'persistent poll error was logged on repeated ticks');
assert(shouldReportPollError(reportedPollErrors, new Error('unavailable'), 'read:sources') &&
    shouldReportPollError(reportedPollErrors, new Error('different cause'), 'read:pending'),
    'different poll error cause was suppressed');
clearPollError(reportedPollErrors, 'read:pending');
assert(shouldReportPollError(reportedPollErrors, new Error('unavailable'), 'read:pending'),
    'poll error was not reported after successful recovery reset');

const notificationErrors = new Set();
for (let attempt = 0; attempt < 4; attempt++) {
    // Successful pending and source reads do not clear a notification failure.
    const report = shouldReportNotificationError(notificationErrors, 'sample@example.org', new Error('Shell rejected update'));
    assert(report === (attempt === 0),
        'notification failure did not deduplicate by UUID across successful reads');
}
assert(shouldReportNotificationError(notificationErrors, 'other@example.org', new Error('Shell rejected update')),
    'notification failure for another UUID was suppressed');
for (let index = 0; index < 80; index++) {
    const uuid = `pending-${index}@example.org`;
    assert(shouldReportNotificationError(notificationErrors, uuid, new Error('Shell rejected update')),
        'distinct pending notification failure was suppressed');
    assert(!shouldReportNotificationError(notificationErrors, uuid, new Error('Shell rejected update')),
        'notification failure was evicted while its target remained pending');
}
for (let index = 0; index < 40; index++) {
    const reported = shouldReportNotificationError(notificationErrors, 'sample@example.org',
        new Error(`changing cause ${index}`));
    assert(reported === (index < 7), 'changing notification causes were not capped per UUID');
}
assert([...notificationErrors].filter(item => item.startsWith('notify:sample@example.org: ')).length === 8,
    'notification diagnostics exceeded their per-UUID bound');
assert(notificationErrors.has('notify:pending-79@example.org: Shell rejected update'),
    'changing causes for one UUID evicted another pending UUID');
clearNotificationError(notificationErrors, 'sample@example.org');
assert(shouldReportNotificationError(notificationErrors, 'sample@example.org', new Error('Shell rejected update')),
    'notification failure was not reported after successful notification recovery/removal');
const resolvedNotificationErrors = new Set();
shouldReportNotificationError(resolvedNotificationErrors, 'vanished@example.org', new Error('Shell rejected update'));
shouldReportNotificationError(resolvedNotificationErrors, 'live@example.org', new Error('Shell rejected update'));
shouldReportPollError(resolvedNotificationErrors, new Error('CLI unavailable'), 'read:sources');
clearResolvedNotificationErrors(resolvedNotificationErrors, new Set(['live@example.org']));
assert(!resolvedNotificationErrors.has('notify:vanished@example.org: Shell rejected update') &&
    resolvedNotificationErrors.has('notify:live@example.org: Shell rejected update') &&
    resolvedNotificationErrors.has('read:sources: CLI unavailable'),
    'resolved notification cleanup did not preserve live UUID and read diagnostics');
assert(shouldReportNotificationError(resolvedNotificationErrors, 'vanished@example.org', new Error('Shell rejected update')) &&
    !shouldReportNotificationError(resolvedNotificationErrors, 'vanished@example.org', new Error('Shell rejected update')),
    'returned UUID failure did not report once and deduplicate again');

const valid = JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [
    {uuid: 'sample@example.org', url: 'https://github.com/owner/repo', mode: 'notify', installed_version: null, available_version: 'v2', state: 'pending'},
]});
for (const raw of [undefined, null, 42, {}]) {
    rejected(() => validateResponse(raw, 'sources'), '');
}
const rows = validateResponse(valid, 'sources');
assert(rows.length === 1 && rows[0].installed_version === null, 'nullable version did not survive');
assert(sourceTitle(rows[0]) === 'sample' && sourceSummary(rows[0]).includes('Update ready · v2'), 'legacy source presentation is wrong');
assert(sourceTechnicalDetails(rows[0]).includes('UUID: sample@example.org') &&
    sourceTechnicalDetails(rows[0]).includes('Mode: Notify me') &&
    sourceTechnicalDetails(rows[0]).includes('Available version: v2'), 'technical details lost UUID, mode, or version');
for (const name of [undefined, null, '<b>unsafe</b>', `${'x'.repeat(81)}`]) {
    const row = {uuid: 'demo@example.org', url: 'https://github.com/owner/repo', mode: 'notify', installed_version: '1', available_version: null, state: 'installed'};
    if (name !== undefined) row.display_name = name;
    const source = JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [row]});
    const accepted = validateResponse(source, 'sources')[0];
    assert(sourceTitle(accepted) === 'demo', 'absent or invalid decorative name did not use the safe UUID fallback');
}
const noCandidate = validateResponse(JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [
    {uuid: 'plain@example.org', url: 'https://github.com/owner/repo', mode: 'notify', installed_version: 'v1', available_version: null, state: 'installed'},
]}), 'sources')[0];
assert(!sourceSummary(noCandidate).toLowerCase().includes('up to date'), 'absence of a known candidate was presented as up to date');
assert(subprocessPipeFlags(false) === (Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE), 'read pipe flags were not exact');
assert(subprocessPipeFlags(true) === (Gio.SubprocessFlags.STDIN_PIPE | Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE), 'apply pipe flags were not exact');
assert(!hasUnsafeWritePermissions(0o755) && !hasUnsafeWritePermissions(0o4755) &&
    hasUnsafeWritePermissions(0o020) && hasUnsafeWritePermissions(0o002), 'permission write masks were not exact');
assert(hasAnyExecutePermission(0o100) && hasAnyExecutePermission(0o010) && hasAnyExecutePermission(0o001) && !hasAnyExecutePermission(0o600), 'permission execute masks were not exact');
assert(sourceSummary({...noCandidate, state: 'conflict'}).startsWith('Needs attention'), 'conflict was not presented as a warning');
assert(sourceSummary({...noCandidate, state: 'registered', installed_version: null}).startsWith('Registered'), 'registered-only source was described as installed');
const hostileVersion = sourceSummary({uuid: 'markup@example.org', url: 'https://github.com/owner/repo', mode: 'notify',
    installed_version: null, available_version: `<b>${'v'.repeat(200)}</b>\nnext`, state: 'pending'});
assert(hostileVersion.length <= 120 && !hostileVersion.includes('\n') && hostileVersion.includes('<b>'),
    'version text was not bounded and preserved as plain text');
const validNameRow = validateResponse(JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [
    {uuid: 'valid@example.org', display_name: 'Human Name (51)', url: 'https://github.com/owner/repo', mode: 'notify', installed_version: null, available_version: null, state: 'registered'},
]}), 'sources')[0];
assert(sourceTitle(validNameRow) === 'Human Name (51)', 'bounded display name was not used for presentation');
for (const uuid of ['_.-@.-_', 'a'.repeat(127) + '@' + 'b'.repeat(127)]) {
    const raw = JSON.stringify({format: 'extstream-companion-pending', version: 1, pending: [{uuid, version: '<b>v1</b>'}]});
    assert(validateResponse(raw, 'pending').length === 1, `valid UUID edge case rejected: ${uuid.length}`);
}
for (const uuid of ['sample@example.org\n', 'sample@example.org\r', 'sample@example.org\u0000', 'sample@exam\u007fple.org']) {
    const raw = JSON.stringify({format: 'extstream-companion-pending', version: 1, pending: [{uuid, version: 'v'}]});
    rejected(() => validateResponse(raw, 'pending'), 'UUID');
}
assert(validateResponse(JSON.stringify({format: 'extstream-companion-pending', version: 1, pending: [{uuid: 'sample@example.org', version: 'v2'}]}), 'pending').length === 1, 'pending view rejected');
for (const state of ['installed', 'registered', 'pending', 'conflict', 'unknown']) {
    const value = {format: 'extstream-companion-sources', version: 1, sources: [
        {uuid: `${state}@example.org`, url: 'https://github.com/owner/repo', mode: 'auto', installed_version: null, available_version: null, state},
    ]};
    assert(validateResponse(JSON.stringify(value), 'sources')[0].state === state, `state ${state} rejected`);
}
for (const raw of ['{', JSON.stringify({format: 'other', version: 1, sources: []}),
    JSON.stringify({format: 'extstream-companion-sources', version: 2, sources: []}),
    JSON.stringify({format: 'extstream-companion-pending', version: 1, entries: []}),
    JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [{uuid: 'bad uuid'}]}),
    ...['@x', 'x@', '.@x', '..@x', 'x@y@z', 'a'.repeat(256) + '@x', 'é@x'].map(uuid => JSON.stringify({format: 'extstream-companion-pending', version: 1, pending: [{uuid, version: 'v'}]})),
    ...['https://github.com/-bad/repo', 'https://github.com/bad-/repo', 'https://github.com/a--b/repo', `https://github.com/${'a'.repeat(40)}/repo`, 'https://github.com/a/.', 'https://github.com/a/..', 'https://github.com/a/repo.git', `https://github.com/a/${'r'.repeat(101)}`, 'https://github.com/a/repo/', 'https://github.com/Owner/Repo'].map(url => JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [{uuid: 'x@y', url, mode: 'notify', installed_version: null, available_version: null, state: 'unknown'}]})),
    JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [{uuid: 'bad@example.org', url: 'https://github.com/o/r', mode: 'unknown', installed_version: 5, available_version: null, state: 'installed'}]}),
    JSON.stringify({format: 'extstream-companion-sources', version: 1, sources: [
        {uuid: 'same@example.org', url: 'https://github.com/a/b', mode: 'auto', installed_version: null, available_version: null, state: 'unknown'},
        {uuid: 'same@example.org', url: 'https://github.com/a/b', mode: 'auto', installed_version: null, available_version: null, state: 'unknown'},
    ]})]) rejected(() => validateResponse(raw, 'sources'), '');

const sourceRow = (uuid, version = 'v2', state = 'pending') => ({uuid,
    url: 'https://github.com/owner/repo', mode: 'notify', installed_version: 'v1',
    available_version: version, state});
const pendingRow = (uuid, version = 'v2') => ({uuid, version});
const native = new Map();
const lookup = uuid => native.get(uuid) ?? null;
const emit = (pending, sources) => {
    const eligible = eligibleNotifications(pending, sources, lookup);
    for (const item of eligible) native.set(item.uuid, {hasUpdate: true});
    return eligible.map(item => item.uuid);
};
const invalidDecorativeName = {uuid: 'decorative@example.org', display_name: '<b>bad</b>',
    url: 'https://github.com/owner/repo', mode: 'notify', installed_version: 'v1',
    available_version: 'v2', state: 'pending'};
const polledDecorativeRow = validateResponse(JSON.stringify({format: 'extstream-companion-sources', version: 1,
    sources: [invalidDecorativeName]}), 'sources')[0];
native.set(polledDecorativeRow.uuid, {hasUpdate: false});
assert(sourceTitle(polledDecorativeRow) === 'decorative' &&
    emit([pendingRow(polledDecorativeRow.uuid, 'v2')], [polledDecorativeRow]).length === 1,
    'invalid decorative name blocked the safe source fallback or notification poll');
const negatives = [pendingRow('unknown@example.org'), pendingRow('mismatch@example.org'),
    pendingRow('state@example.org')];
assert(emit(negatives, [sourceRow('mismatch@example.org', 'v3'), sourceRow('state@example.org', 'v2', 'unknown')]).length === 0,
    'unknown UUID, mismatched version, or unknown source state was notified');
native.set('already@example.org', {hasUpdate: true});
assert(emit([pendingRow('already@example.org')], [sourceRow('already@example.org')]).length === 0,
    'existing native hasUpdate was notified again');
const repeatPending = [pendingRow('repeat@example.org')];
const repeatSources = [sourceRow('repeat@example.org')];
native.set('repeat@example.org', {hasUpdate: false});
assert(emit(repeatPending, repeatSources).length === 1 && emit(repeatPending, repeatSources).length === 0,
    'repeated ordinary poll did not rely on native hasUpdate deduplication');
for (let i = 0; i < 300; i++) {
    const uuid = `old-${i}@example.org`;
    native.set(uuid, {hasUpdate: true});
}
native.set('later@example.org', {hasUpdate: false});
assert(emit([pendingRow('later@example.org')], [sourceRow('later@example.org')]).length === 1,
    'later unseen UUID was blocked after many previous notifications');

const dir = `${GLib.get_home_dir()}/.extstream-companion-test-${GLib.get_monotonic_time()}`;
Gio.File.new_for_path(dir).make_directory(null);
const executable = `${dir}/extstream-fixture`;
const argvLog = `${dir}/argv`;
const validationSpawn = `${dir}/validation-spawn`;
const pendingValid = JSON.stringify({format: 'extstream-companion-pending', version: 1, pending: []});
const script = `#!/bin/sh\nprintf '%s\\n' "$@" > '${argvLog}'\nif [ "$1" = pending ] && [ "$2" = --json ]; then printf '%s' '${pendingValid}'; else printf '%s' '${valid}'; fi\n`;
GLib.file_set_contents(executable, script);
Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
try {
    let sourceCreated = 0;
    let sourceRemoved = 0;
    deadlineMs = 40;
    configureClient();
    configureClient({
        metadata: (_file, cancellable) => new Promise((_resolve, rejectPromise) => {
            let timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
                timer = 0;
                rejectPromise(new Error('fixture metadata delay completed'));
                return GLib.SOURCE_REMOVE;
            });
            cancellable.connect(() => {
                if (timer) GLib.Source.remove(timer);
                rejectPromise(new Error('fixture metadata query cancelled'));
            });
        }),
        sourceObserver: {created: () => sourceCreated++, removed: () => sourceRemoved++},
    });
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nopen('${validationSpawn}','w').write('spawned')\nprint(${JSON.stringify(valid)})\n`);
    await rejectedAsync(() => client.readView(executable, 'sources'), 'Extstream command timed out after 30 seconds.');
    assert(!GLib.file_test(validationSpawn, GLib.FileTest.EXISTS), 'timed-out metadata validation spawned the executable');
    assert(sourceCreated === 1 && sourceRemoved === 1, 'deadline source was not removed exactly once after metadata timeout');
    configureClient();
    deadlineMs = 1_000;
    configureClient();
    const validationCancel = new Gio.Cancellable();
    configureClient({metadata: (_file, cancellable) => new Promise((_resolve, rejectPromise) => {
        cancellable.connect(() => rejectPromise(new Error('metadata query cancelled')));
    })});
    const validating = client.readView(executable, 'sources', validationCancel);
    validationCancel.cancel();
    await rejectedAsync(() => validating, 'cancelled');
    assert(!GLib.file_test(validationSpawn, GLib.FileTest.EXISTS), 'cancelled metadata validation spawned the executable');
    configureClient();
    await rejectedAsync(() => client.validateExecutable('/'), 'not a regular executable');
    await rejectedAsync(() => client.validateExecutable(''), 'Extstream setup has not selected a trusted executable.');
    try { await client.validateExecutable(`${dir}/absent`); throw new Error('missing executable was accepted'); }
    catch (error) {
        assert(String(error).includes('refresh-companion'), 'missing executable did not explain refresh-only repair');
        assert(!String(error).includes('setup again'), 'missing executable recommended setup');
    }
    GLib.file_set_contents(executable, script);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    await client.validateExecutable(executable);
    const result = await client.readView(executable, 'sources');
    assert(result.length === 1, 'subprocess result missing source');
    const [ok, args] = GLib.file_get_contents(argvLog);
    assert(ok && new TextDecoder().decode(args) === 'sources\n--json\n', 'argv was not fixed');
    await client.readView(executable, 'pending');
    const [pendingOk, pendingArgs] = GLib.file_get_contents(argvLog);
    assert(pendingOk && new TextDecoder().decode(pendingArgs) === 'pending\n--json\n', 'pending argv was not fixed');
    const previewValue = {format: 'extstream-companion-install-preview', version: 1,
        repository_url: 'https://github.com/owner/repo', repository_id: '123', owner_id: '456',
        uuid: 'sample@example.org', display_name: 'Sample', release_tag: 'v2', release_id: '789',
        asset_name: 'sample.zip', asset_id: '790', digest: `sha256:${'a'.repeat(64)}`,
        gnome_major: 51, registered_only: false, existing_mode: null, available_modes: ['notify', 'auto']};
    const previewJson = JSON.stringify(previewValue);
    const preview = validatePreview(previewJson, previewValue.repository_url);
    assert(Object.isFrozen(preview) && Object.isFrozen(preview.available_modes), 'preview was not deeply immutable');
    try { await client.applyInstall(executable, Object.freeze({...preview}), 'notify'); throw new Error('copied frozen preview was accepted'); }
    catch (error) { assert(String(error).includes('immutable validated preview'), 'copied preview did not fail token check'); }
    const preCancelled = new Gio.Cancellable(); preCancelled.cancel();
    try { await client.applyInstall(executable, preview, 'notify', preCancelled); throw new Error('pre-cancelled apply was accepted'); }
    catch (error) { assert(String(error).includes('cancelled'), 'pre-cancelled apply error was unclear'); }
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport json,sys\nwith open('${argvLog}', 'w') as f: json.dump(sys.argv[1:], f)\nsys.stdout.write(${JSON.stringify(previewJson)})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    const previewFromChild = await client.previewInstall(executable, previewValue.repository_url);
    const [previewArgvOk, previewArgvBytes] = GLib.file_get_contents(argvLog);
    assert(previewArgvOk && JSON.stringify(JSON.parse(new TextDecoder().decode(previewArgvBytes))) === JSON.stringify(['install', previewValue.repository_url, '--preview-json']), 'preview argv was not fixed');

    const beforeLaunchMarker = `${dir}/before-launch-mutation`;
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nopen('${beforeLaunchMarker}','w').write('launched')\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    deadlineMs = 40;
    configureClient();
    configureClient({metadata: (_file, cancellable) => new Promise((_resolve, rejectPromise) => {
        cancellable.connect(() => rejectPromise(new Error('metadata query cancelled')));
    })});
    await rejectedAsync(() => client.applyInstall(executable, preview, 'notify'),
        'Extstream command timed out before launch; no installation change was started.');
    assert(!GLib.file_test(beforeLaunchMarker, GLib.FileTest.EXISTS), 'pre-launch timeout spawned a mutation child');
    deadlineMs = 1_000;
    configureClient();
    configureClient();
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100777, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.applyInstall(executable, preview, 'notify'); throw new Error('unsafe executable trust was accepted for mutation'); }
    catch (error) {
        assert(String(error).includes('unsafe ownership or permissions') && !String(error).includes('uncertain'),
            'before-launch trust failure was incorrectly reported as uncertain');
    }
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    const validatingMutation = new Gio.Cancellable();
    let validationStartedResolve;
    const validationStarted = new Promise(resolve => { validationStartedResolve = resolve; });
    configureClient({metadata: (_file, cancellable) => new Promise((_resolve, rejectPromise) => {
        validationStartedResolve();
        cancellable.connect(() => rejectPromise(new Error('metadata query cancelled')));
    })});
    const cancelledDuringValidation = client.applyInstall(executable, preview, 'notify', validatingMutation);
    await validationStarted;
    validatingMutation.cancel();
    try { await cancelledDuringValidation; throw new Error('mutation cancelled during validation was accepted'); }
    catch (error) {
        assert(String(error).includes('cancelled') && !String(error).includes('uncertain'),
            'mutation cancellation during validation claimed an uncertain outcome');
    }
    assert(!GLib.file_test(beforeLaunchMarker, GLib.FileTest.EXISTS),
        'mutation cancellation during validation spawned a child');
    configureClient();
    const preCancelledMutation = new Gio.Cancellable();
    preCancelledMutation.cancel();
    await rejectedAsync(() => client.applyInstall(executable, preview, 'notify', preCancelledMutation), 'cancelled');
    assert(!GLib.file_test(beforeLaunchMarker, GLib.FileTest.EXISTS), 'pre-launch cancellation spawned a mutation child');
    print('Mutation timeout and cancellation before launch started no child and did not claim an uncertain outcome');
    deadlineMs = 30_000;
    configureClient();
    assert(previewFromChild.uuid === preview.uuid, 'preview result identity changed');
    for (const invalid of [
        {...previewValue, digest: 'a'.repeat(64)}, {...previewValue, digest: `sha256:${'A'.repeat(64)}.`,},
        {...previewValue, repository_id: '0'}, {...previewValue, owner_id: '18446744073709551616'},
        {...previewValue, release_id: 12}, {...previewValue, asset_id: '01'},
        {...previewValue, uuid: 'bad uuid'}, {...previewValue, registered_only: true},
        {...previewValue, available_modes: ['auto', 'notify']}, {...previewValue, unexpected: true},
    ]) rejected(() => validatePreview(JSON.stringify(invalid), previewValue.repository_url), '');
    rejected(() => validatePreview(previewJson, 'https://github.com/other/repo'), '');
    rejected(() => validatePreview(previewJson.replace('"version":1', '"version":1,"version":1'), previewValue.repository_url), 'duplicate');
    const installResult = {format: 'extstream-companion-install-result', version: 1,
        uuid: preview.uuid, installed_tag: preview.release_tag, mode: 'notify'};
    const applyScript = `#!/usr/bin/python3\nimport json,sys\nwith open('${argvLog}', 'w') as f: json.dump({'argv':sys.argv[1:],'stdin':sys.stdin.read()}, f)\nsys.stdout.write(${JSON.stringify(JSON.stringify(installResult))})\n`;
    GLib.file_set_contents(executable, applyScript);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    const applied = await client.applyInstall(executable, preview, 'notify');
    assert(applied.mode === 'notify', 'notify apply result rejected');
    const [applyLogOk, applyLogBytes] = GLib.file_get_contents(argvLog);
    const applyLog = JSON.parse(new TextDecoder().decode(applyLogBytes));
    assert(applyLogOk && JSON.stringify(applyLog.argv) === JSON.stringify(['install', previewValue.repository_url, '--apply-json', 'notify']), 'apply argv was not fixed');
    assert(applyLog.stdin === `${previewJson}\n`, 'apply did not send exact validated preview bytes and close stdin');
    const autoResult = {...installResult, mode: 'auto'};
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport sys\nsys.stdin.read()\nsys.stdout.write(${JSON.stringify(JSON.stringify(autoResult))})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    assert((await client.applyInstall(executable, preview, 'auto')).mode === 'auto', 'auto apply result rejected');
    try { await client.applyInstall(executable, preview, 'invalid'); throw new Error('missing mode was accepted'); }
    catch (error) { assert(String(error).includes('notify or auto'), 'missing mode did not fail explicitly'); }
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport sys,time\nsys.stdin.read(); time.sleep(0.6)\nsys.stdout.write(${JSON.stringify(JSON.stringify(installResult))})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    const slowApply = client.applyInstall(executable, preview, 'notify');
    try { await client.readView(executable, 'pending'); throw new Error('concurrent operation was accepted'); }
    catch (error) { assert(String(error).includes('already in progress'), 'busy slot was not retained during apply'); }
    assert((await slowApply).mode === 'notify', 'slow apply failed');
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport sys\nsys.stdin.read()\nsys.stdout.write(${JSON.stringify(JSON.stringify({...installResult, uuid: 'other@example.org'}))})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.applyInstall(executable, preview, 'notify'); throw new Error('mismatched apply result was accepted'); }
    catch (error) { assert(String(error).includes('uncertain'), 'mismatched result lacked recovery guidance'); }
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport sys\nsys.stdin.read(); sys.stdout.write('{')\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.applyInstall(executable, preview, 'notify'); throw new Error('malformed apply result was accepted'); }
    catch (error) { assert(String(error).includes('uncertain') && String(error).includes('recover --dry-run'), 'malformed apply result lacked inspection guidance'); }
    GLib.file_set_contents(executable, '#!/bin/sh\ncat >/dev/null\nprintf "repository is already installed\\n" >&2\nexit 3\n');
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.applyInstall(executable, preview, 'notify'); throw new Error('CLI apply failure was accepted'); }
    catch (error) { assert(String(error).includes('repository is already installed') && !String(error).includes('outcome may be uncertain'), 'CLI diagnosis was not preserved as plain stderr'); }
    deadlineMs = 150;
    configureClient();
    const completionMarker = `${dir}/completed`;
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport sys,time\nsys.stdin.read(); time.sleep(0.8); open('${completionMarker}','w').write('done'); sys.stdout.write(${JSON.stringify(JSON.stringify(installResult))})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.applyInstall(executable, preview, 'notify'); throw new Error('timed out apply was accepted'); }
    catch (error) { assert(String(error).includes('outcome is uncertain'), 'apply timeout did not report uncertain outcome'); }
    assert(!GLib.file_test(completionMarker, GLib.FileTest.EXISTS), 'timed out apply child was killed or completed before deadline assertion');
    try { await client.readView(executable, 'pending'); throw new Error('operation slot was released while timed out mutation was alive'); }
    catch (error) { assert(String(error).includes('already in progress'), 'busy slot was not retained after apply timeout'); }
    await new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, 900, () => { resolve(); return GLib.SOURCE_REMOVE; }));
    assert(GLib.file_test(completionMarker, GLib.FileTest.EXISTS), 'timed out mutation did not finish naturally');
    GLib.unlink(completionMarker);
    await new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => { resolve(); return GLib.SOURCE_REMOVE; }));
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nprint(${JSON.stringify(valid)})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    assert((await client.readView(executable, 'sources')).length === 1,
        'client owner remained stale after the timed out child and pipes settled');
    deadlineMs = 1_000;
    configureClient();
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport os,sys,time\nsys.stdin.read(); sys.stdout.buffer.write(b'x' * (2 * 1024 * 1024)); sys.stderr.buffer.write(b'y' * (2 * 1024 * 1024)); sys.stdout.flush(); sys.stderr.flush(); time.sleep(0.4); open('${completionMarker}','w').write('done')\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    const overflowApply = client.applyInstall(executable, preview, 'notify');
    try { await client.readView(executable, 'pending'); throw new Error('overflowing apply released the operation slot early'); }
    catch (error) { assert(String(error).includes('already in progress'), 'overflowing apply did not retain busy slot'); }
    try { await overflowApply; throw new Error('oversized mutation output was accepted'); }
    catch (error) { assert(String(error).includes('256 KiB'), 'oversized mutation output did not fail closed'); }
    assert(GLib.file_test(completionMarker, GLib.FileTest.EXISTS), 'oversized mutation was terminated instead of drained');
    GLib.unlink(completionMarker);
    GLib.file_set_contents(executable, "#!/usr/bin/python3\nimport os,sys,time\nsys.stdin.read(); os.write(1,b'\\xff'); time.sleep(0.4); open('" + completionMarker + "','w').write('done')\n");
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    const invalidApply = client.applyInstall(executable, preview, 'notify');
    try { await client.readView(executable, 'pending'); throw new Error('invalid-result apply released the operation slot early'); }
    catch (error) { assert(String(error).includes('already in progress'), 'invalid-result apply did not retain busy slot'); }
    try { await invalidApply; throw new Error('invalid UTF-8 mutation output was accepted'); }
    catch (error) { assert(String(error).includes('encoded data') || String(error).includes('UTF-8'), 'invalid mutation output did not fail closed'); }
    assert(GLib.file_test(completionMarker, GLib.FileTest.EXISTS), 'invalid-result mutation was terminated');
    GLib.unlink(completionMarker);
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport sys\nsys.stdin.read()\nsys.stdout.write(${JSON.stringify(JSON.stringify(installResult))})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    assert((await client.applyInstall(executable, preview, 'notify')).mode === 'notify', 'operation slot remained busy after timed out child settled');
    GLib.file_set_contents(executable, '#!/bin/sh\nprintf hostile-error >&2\nexit 7\n');
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.readView(executable, 'sources'); throw new Error('nonzero child was accepted'); }
    catch (error) { assert(String(error).includes('hostile-error'), 'stderr was not reported as plain text'); }
    GLib.file_set_contents(executable, `#!/bin/sh\nprintf '%s' '${'x'.repeat(257 * 1024)}'\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.readView(executable, 'sources'); throw new Error('oversized stdout was accepted'); }
    catch (error) { assert(String(error).includes('256 KiB'), 'stdout limit did not fail closed'); }
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport sys\nsys.stderr.write('x' * (257 * 1024))\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.readView(executable, 'sources'); throw new Error('oversized stderr was accepted'); }
    catch (error) { assert(String(error).includes('256 KiB'), 'stderr limit did not fail closed'); }
    const spawnMarker = `${dir}/pre-cancelled-spawn`;
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nopen('${spawnMarker}','w').write('spawned')\nprint(${JSON.stringify(valid)})\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    const alreadyCancelled = new Gio.Cancellable(); alreadyCancelled.cancel();
    try { await client.readView(executable, 'sources', alreadyCancelled); throw new Error('pre-cancelled read was accepted'); }
    catch (error) { assert(String(error).includes('cancelled'), 'pre-cancelled read did not report cancellation'); }
    assert(!GLib.file_test(spawnMarker, GLib.FileTest.EXISTS), 'pre-cancelled read spawned the executable');
    await rejectedAsync(async () => client.readView(executable, 'unsupported'), 'Unsupported Extstream read kind.');
    await rejectedAsync(async () => client.readView(23, 'sources'), 'executable path must be a string');
    assert(!GLib.file_test(spawnMarker, GLib.FileTest.EXISTS), 'invalid runtime arguments spawned the executable');
    const cancellation = new Gio.Cancellable();
    GLib.file_set_contents(executable, '#!/usr/bin/python3\nimport subprocess,time\nsubprocess.Popen(["/bin/sleep","2"])\ntime.sleep(30)\n');
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    let cancellationSourcesCreated = 0;
    let cancellationSourcesRemoved = 0;
    configureClient({sourceObserver: {
        created: () => cancellationSourcesCreated++,
        removed: () => cancellationSourcesRemoved++,
    }});
    const pending = client.readView(executable, 'sources', cancellation);
    try { await client.readView(executable, 'pending'); throw new Error('overlapping invocation was accepted'); }
    catch (error) { assert(String(error).includes('already in progress'), 'overlap rejection failed'); }
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => { cancellation.cancel(); return GLib.SOURCE_REMOVE; });
    const cancelStart = GLib.get_monotonic_time();
    try { await pending; throw new Error('cancelled process was accepted'); }
    catch (error) { assert(String(error).includes('cancelled'), 'cancellation failed'); }
    assert(GLib.get_monotonic_time() - cancelStart < 1_000_000, 'cancelled read waited for descendant-held output pipes');
    assert(cancellationSourcesCreated === 2 && cancellationSourcesRemoved === 2,
        'grace-expiry deadline and cleanup sources were not both removed');
    configureClient();
    const fastCancellation = new Gio.Cancellable();
    GLib.file_set_contents(executable, '#!/usr/bin/python3\nimport time\ntime.sleep(30)\n');
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    let fastSourcesCreated = 0;
    let fastSourcesRemoved = 0;
    configureClient({sourceObserver: {
        created: () => fastSourcesCreated++,
        removed: () => fastSourcesRemoved++,
    }});
    const fastRead = client.readView(executable, 'sources', fastCancellation);
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => { fastCancellation.cancel(); return GLib.SOURCE_REMOVE; });
    await rejectedAsync(() => fastRead, 'cancelled');
    assert(fastSourcesCreated === 2 && fastSourcesRemoved === 2,
        'fast-reaping deadline and cleanup sources were not both removed');
    print('Cancellation cleanup: fast reaping and grace expiry both removed all tracked sources');
    configureClient();
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport os\nos.write(1, b'\\xff')\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.readView(executable, 'sources'); throw new Error('invalid UTF-8 was accepted'); }
    catch (error) { assert(String(error).includes('encoded data') || String(error).includes('UTF-8'), 'invalid UTF-8 did not fail closed'); }
    GLib.file_set_contents(executable, `#!/usr/bin/python3\nimport os,time\nos.close(1); os.close(2); time.sleep(60)\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.readView(executable, 'sources'); throw new Error('hanging child was accepted'); }
    catch (error) {
        assert(String(error) === 'Error: Extstream command timed out after 30 seconds.',
            'launched read timeout did not preserve its ordinary timeout message');
    }
    GLib.file_set_contents(executable, `#!/bin/sh\nprintf '%s' '${valid}'\n`);
    Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    assert((await client.readView(executable, 'sources')).length === 1, 'fresh retry after timeout failed');
    deadlineMs = 30_000;
    configureClient();
    const symlink = `${dir}/link`;
    Gio.File.new_for_path(symlink).make_symbolic_link(executable, null);
    try { await client.validateExecutable(symlink); throw new Error('unsafe launcher was accepted'); }
    catch (error) {
        assert(String(error).includes('refusing to run it'), 'unsafe launcher did not report trust refusal');
        assert(!String(error).includes('setup'), 'unsafe launcher promised setup repair');
    }
    await rejectedAsync(() => client.validateExecutable(dir), 'not a regular executable');
    const noexec = `${dir}/not-executable`;
    GLib.file_set_contents(noexec, '#!/bin/sh\nexit 0\n');
    Gio.File.new_for_path(noexec).set_attribute_uint32('unix::mode', 0o100600, Gio.FileQueryInfoFlags.NONE, null);
    await rejectedAsync(() => client.validateExecutable(noexec), 'not a regular executable');
    const writable = `${dir}/writable-executable`;
    GLib.file_set_contents(writable, '#!/bin/sh\nexit 0\n');
    Gio.File.new_for_path(writable).set_attribute_uint32('unix::mode', 0o100777, Gio.FileQueryInfoFlags.NONE, null);
    try { await client.validateExecutable(writable); throw new Error('writable launcher was accepted'); }
    catch (error) {
        assert(String(error).includes('unsafe ownership or permissions'), 'writable launcher did not report trust refusal');
        assert(!String(error).includes('setup'), 'writable launcher promised setup repair');
    }
    // Typed source-action preview/apply protocol.
    const sourceUuid = 'sample@example.org';
    const sourceMarker = `${dir}/source-spawned`;
    const sourceLog = `${dir}/source-log`;
    const sourcePreviewValue = (action, overrides = {}) => ({format: 'extstream-companion-source-action-preview', version: 1,
        uuid: sourceUuid, action, repository_url: 'https://github.com/owner/repo', repository_id: '123', owner_id: '456',
        release_tag: 'v2', release_id: '789', asset_id: '790', digest: `sha256:${'a'.repeat(64)}`,
        current_mode: 'auto', verified_baseline: true, pending: false, has_previous: false, restrictions: [],
        warning: action === 'auto' ? 'Future compatible verified stable updates may be delivered without prompts.' : '',
        state_binding: `sha256:${'b'.repeat(64)}`, ...overrides});
    const setChild = body => {
        GLib.file_set_contents(executable, `#!/usr/bin/python3\n${body}\n`);
        Gio.File.new_for_path(executable).set_attribute_uint32('unix::mode', 0o100700, Gio.FileQueryInfoFlags.NONE, null);
    };
    const readText = path => new TextDecoder().decode(GLib.file_get_contents(path)[1]);
    const trusted = action => validateSourceActionPreview(JSON.stringify(sourcePreviewValue(action)), sourceUuid, action);
    const resultJson = (action, overrides = {}) => JSON.stringify({format: 'extstream-companion-source-action-result', version: 1, uuid: sourceUuid, action, ...overrides});
    const expectFailure = async (thunk, fragment) => {
        try { await thunk(); }
        catch (error) { assert(String(error).includes(fragment), `Unexpected source action error: ${error}`); return; }
        throw new Error(`Expected source action rejection containing ${fragment}`);
    };
    for (const action of ['notify', 'auto', 'remove']) {
        const preview = trusted(action);
        assert(Object.isFrozen(preview) && Object.isFrozen(preview.restrictions) && preview.action === action, `${action} source preview was not immutable`);
    }
    const restrictedRemove = validateSourceActionPreview(JSON.stringify(sourcePreviewValue('remove', {pending: true, restrictions: ['pending delivery blocks source removal']})), sourceUuid, 'remove');
    assert(restrictedRemove.restrictions.length === 1, 'source restriction was not preserved');
    const missingWarning = sourcePreviewValue('notify'); delete missingWarning.warning;
    const sourceInvalid = [
        missingWarning,
        {...sourcePreviewValue('notify'), extra: true},
        sourcePreviewValue('notify', {version: 2}),
        sourcePreviewValue('notify', {format: 'other'}),
        sourcePreviewValue('notify', {pending: 'no'}),
        sourcePreviewValue('notify', {has_previous: null}),
        sourcePreviewValue('notify', {restrictions: 'none'}),
        sourcePreviewValue('notify', {restrictions: [1]}),
        sourcePreviewValue('notify', {current_mode: 'remove'}),
        sourcePreviewValue('notify', {release_tag: ''}),
        sourcePreviewValue('notify', {repository_id: '0'}),
        sourcePreviewValue('notify', {asset_id: 790}),
        sourcePreviewValue('notify', {digest: 'a'.repeat(64)}),
        sourcePreviewValue('notify', {state_binding: 'sha256:zz'}),
        sourcePreviewValue('notify', {repository_url: 'https://github.com/Owner/repo'}),
        sourcePreviewValue('notify', {warning: null}),
        sourcePreviewValue('notify', {uuid: 'other@example.org'}),
        sourcePreviewValue('auto'),
    ];
    for (const value of sourceInvalid) rejected(() => validateSourceActionPreview(JSON.stringify(value), sourceUuid, 'notify'), '');
    rejected(() => validateSourceActionPreview(JSON.stringify(sourcePreviewValue('notify')).replace('"version":1', '"version":1,"version":1'), sourceUuid, 'notify'), 'duplicate');
    rejected(() => validateSourceActionPreview(JSON.stringify(sourcePreviewValue('notify')), sourceUuid, 'remove'), '');
    // Invalid input and explicit cancellation must not spawn the executable.
    if (GLib.file_test(sourceMarker, GLib.FileTest.EXISTS)) GLib.unlink(sourceMarker);
    setChild(`open('${sourceMarker}','w').write('spawned')\nprint('{}')`);
    await expectFailure(() => client.previewSourceAction(executable, 'bad uuid', 'notify'), 'valid UUID');
    await expectFailure(() => client.previewSourceAction(executable, sourceUuid, 'unknown'), 'valid UUID');
    await expectFailure(() => client.previewSourceAction(executable, sourceUuid, 'remove '), 'valid UUID');
    await expectFailure(() => client.applySourceAction(executable, {...trusted('notify')}), 'immutable validated preview');
    await expectFailure(() => client.applySourceAction(executable, restrictedRemove), 'restricts this source action');
    const preCancelledSource = new Gio.Cancellable(); preCancelledSource.cancel();
    await expectFailure(() => client.previewSourceAction(executable, sourceUuid, 'notify', preCancelledSource), 'cancelled');
    await expectFailure(() => client.applySourceAction(executable, trusted('notify'), preCancelledSource), 'cancelled');
    assert(!GLib.file_test(sourceMarker, GLib.FileTest.EXISTS), 'invalid, restricted, or cancelled source action spawned the executable');
    // Valid previews are fixed argv and immutable; apply records exact argv and reviewed bytes.
    for (const action of ['notify', 'auto', 'remove']) {
        setChild(`import json,sys\nopen('${sourceLog}','w').write(json.dumps(sys.argv[1:]))\nsys.stdout.write(${JSON.stringify(JSON.stringify(sourcePreviewValue(action)))})`);
        const preview = await client.previewSourceAction(executable, sourceUuid, action);
        assert(Object.isFrozen(preview) && preview.action === action, `${action} preview from child was not immutable`);
        assert(JSON.stringify(JSON.parse(readText(sourceLog))) === JSON.stringify(['source-action', sourceUuid, action, '--preview-json']), `${action} preview argv was not fixed`);
    }
    setChild(`import json,sys\nopen('${sourceLog}','w').write(json.dumps({'argv': sys.argv[1:], 'stdin': sys.stdin.read()}))\nsys.stdout.write(json.dumps({'format': 'extstream-companion-source-action-result', 'version': 1, 'uuid': sys.argv[2], 'action': sys.argv[3]}))`);
    for (const action of ['notify', 'auto', 'remove']) {
        const result = await client.applySourceAction(executable, trusted(action));
        assert(result.format === 'extstream-companion-source-action-result' && result.uuid === sourceUuid && result.action === action, `${action} apply result rejected`);
        const log = JSON.parse(readText(sourceLog));
        assert(JSON.stringify(log.argv) === JSON.stringify(['source-action', sourceUuid, action, '--apply-json']), `${action} apply argv was not fixed`);
        assert(log.stdin === `${JSON.stringify(sourcePreviewValue(action))}\n`, `${action} apply did not send exact reviewed preview bytes`);
    }
    // Wrong, extra, missing, malformed, or mismatched results are uncertain and never retried.
    const notify = trusted('notify');
    for (const body of [
        resultJson('notify', {uuid: 'other@example.org'}),
        resultJson('auto'),
        resultJson('notify', {extra: true}),
        resultJson('notify', {version: 2}),
        `{"format":"extstream-companion-source-action-result","version":1,"uuid":"${sourceUuid}"}`,
        '{',
    ]) {
        setChild(`import sys\nsys.stdin.read()\nsys.stdout.write(${JSON.stringify(body)})`);
        await expectFailure(() => client.applySourceAction(executable, notify), 'uncertain');
    }
    setChild(`import sys\nsys.stdin.read()\nsys.stderr.write('Source state changed; review the action again')\nsys.exit(1)`);
    try { await client.applySourceAction(executable, notify); throw new Error('CLI refusal was accepted'); }
    catch (error) { assert(String(error).includes('Source state changed') && !String(error).includes('uncertain'), 'source CLI refusal was not a plain definitive diagnostic'); }
    setChild(`import sys\nsys.stdout.write('x' * (257 * 1024))`);
    await expectFailure(() => client.previewSourceAction(executable, sourceUuid, 'notify'), '256 KiB');
    setChild(`import sys\nsys.stdout.write('{')`);
    await expectFailure(() => client.previewSourceAction(executable, sourceUuid, 'notify'), 'malformed');
    // Timeouts: read is terminated; mutation keeps the slot until the child settles.
    deadlineMs = 150;
    configureClient();
    setChild(`import time\ntime.sleep(5)`);
    await expectFailure(() => client.previewSourceAction(executable, sourceUuid, 'notify'), 'timed out');
    setChild(`import sys,time\nsys.stdin.read()\ntime.sleep(0.8)\nsys.stdout.write(${JSON.stringify(resultJson('notify'))})`);
    await expectFailure(() => client.applySourceAction(executable, notify), 'uncertain');
    await expectFailure(() => client.previewSourceAction(executable, sourceUuid, 'notify'), 'already in progress');
    await new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, 900, () => { resolve(); return GLib.SOURCE_REMOVE; }));
    deadlineMs = 30_000;
    configureClient();
    // In-flight preview holds the shared slot and cancellation settles it.
    const midFlight = new Gio.Cancellable();
    setChild(`import time\ntime.sleep(30)`);
    const pendingPreview = client.previewSourceAction(executable, sourceUuid, 'notify', midFlight);
    await expectFailure(() => client.readView(executable, 'sources'), 'already in progress');
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => { midFlight.cancel(); return GLib.SOURCE_REMOVE; });
    await expectFailure(() => pendingPreview, 'cancelled');
    setChild(`import sys\nsys.stdout.write(${JSON.stringify(JSON.stringify(sourcePreviewValue('notify')))})`);
    assert((await client.previewSourceAction(executable, sourceUuid, 'notify')).action === 'notify', 'slot remained busy after cancelled source preview');
} finally {
    for (const name of ['link', 'argv', 'pre-cancelled-spawn', 'completed', 'extstream-fixture', 'not-executable', 'writable-executable', 'source-spawned', 'source-log']) GLib.unlink(`${dir}/${name}`);
    GLib.rmdir(dir);
}
print('companion client fixture passed');
