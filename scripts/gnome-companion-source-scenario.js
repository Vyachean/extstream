// Test-only native source-action scenario shared by GNOME CI and the GTK harness.
import GLib from 'gi://GLib';
import {parseInstallUri} from '../companion/install-link.js';

function dispatchInstallUri(uri, reviewWindow) {
    const repositoryUrl = parseInstallUri(uri);
    reviewWindow.openInstallReview(repositoryUrl);
    return repositoryUrl;
}

const TIMEOUT_MS = 20_000;
const LINK_URI = 'extstream://install/github/link-prototype/repository';
const LINK_URL = 'https://github.com/link-prototype/repository';
const REGISTERED = 'registered@example.org';
const INSTALLED = 'installed@example.org';
const PENDING = 'pending@example.org';
const CONFLICT = 'conflict@example.org';
const UNKNOWN = 'unknown@example.org';
const INITIAL_ROWS = [REGISTERED, INSTALLED, PENDING, CONFLICT, UNKNOWN];
const EXPECTED_CALLS = [
    `${INSTALLED} auto --preview-json`, `${INSTALLED} auto --preview-json`,
    `${INSTALLED} notify --preview-json`, `${INSTALLED} auto --preview-json`,
    `${INSTALLED} notify --preview-json`, `${REGISTERED} remove --preview-json`,
    `${PENDING} auto --preview-json`, `${PENDING} remove --preview-json`,
    `${PENDING} notify --preview-json`, `${PENDING} notify --apply-json`,
    `${REGISTERED} auto --preview-json`, `${INSTALLED} notify --preview-json`,
    `${INSTALLED} notify --apply-json`, `${INSTALLED} auto --preview-json`,
    `${INSTALLED} auto --apply-json`, `${CONFLICT} remove --preview-json`,
    `${CONFLICT} remove --apply-json`, `${UNKNOWN} notify --preview-json`,
    `${UNKNOWN} notify --apply-json`, `${PENDING} notify --preview-json`,
    `${PENDING} notify --apply-json`, `${INSTALLED} notify --preview-json`,
    `${INSTALLED} notify --apply-json`, `${INSTALLED} auto --preview-json`,
    `${INSTALLED} auto --apply-json`, `${INSTALLED} remove --preview-json`,
    `${INSTALLED} remove --apply-json`,
];

function sleep(ms) {
    return new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
        resolve();
        return GLib.SOURCE_REMOVE;
    }));
}
function check(condition, message) { if (!condition) throw new Error(message); }
function readText(path) {
    const [ok, bytes] = GLib.file_get_contents(path);
    check(ok, `cannot read ${path}`);
    return new TextDecoder().decode(bytes);
}
function sameJson(left, right) { return JSON.stringify(JSON.parse(left)) === JSON.stringify(JSON.parse(right)); }
export function optionalSnapshot(path) {
    return GLib.file_test(path, GLib.FileTest.EXISTS)
        ? {exists: true, value: readText(path)} : {exists: false, value: ''};
}

/** @knipruntime Imported by generated GJS drivers in scripts/test-gnome-registered.sh. */
export async function runSourceScenario(options) {
    const {home} = options;
    const rowsPath = `${home}/extstream-companion-fixture-populated.json`;
    const statePath = `${home}/extstream-companion-fixture-state`;
    const scenarioPath = `${home}/extstream-companion-source-scenario`;
    const previewPath = `${home}/extstream-companion-preview.json`;
    const originalRows = JSON.parse(readText(rowsPath));
    const originalState = readText(statePath);
    const fixtureScenarioPath = `${home}/extstream-companion-fixture-scenario`;
    const applyCountPath = `${home}/extstream-companion-apply-count`;
    const installArgvPath = `${home}/extstream-companion-ui-argv`;
    const installStdinPath = `${home}/extstream-companion-ui-stdin`;
    const originalFixtureScenario = optionalSnapshot(fixtureScenarioPath);
    const originalApplyCount = optionalSnapshot(applyCountPath);
    const originalInstallArgv = optionalSnapshot(installArgvPath);
    const originalInstallStdin = optionalSnapshot(installStdinPath);
    const originalSourceCalls = optionalSnapshot(`${home}/extstream-companion-source-calls.jsonl`);
    const delayedReached = optionalSnapshot(`${home}/extstream-companion-delayed-sources-reached`);
    const delayedRelease = optionalSnapshot(`${home}/extstream-companion-delayed-sources-release`);
    const hadScenario = GLib.file_test(scenarioPath, GLib.FileTest.EXISTS);
    const originalScenario = hadScenario ? readText(scenarioPath) : '';
    const originalPreview = readText(previewPath);
    try {
        return await runSourceScenarioBody({...options, originalRows});
    } finally {
        GLib.file_set_contents(rowsPath, `${JSON.stringify(originalRows)}\n`);
        GLib.file_set_contents(statePath, originalState);
        GLib.file_set_contents(previewPath, originalPreview);
        for (const [path, snapshot] of [
            [fixtureScenarioPath, originalFixtureScenario], [applyCountPath, originalApplyCount],
            [installArgvPath, originalInstallArgv], [installStdinPath, originalInstallStdin],
            [`${home}/extstream-companion-source-calls.jsonl`, originalSourceCalls],
            [`${home}/extstream-companion-delayed-sources-reached`, delayedReached],
            [`${home}/extstream-companion-delayed-sources-release`, delayedRelease],
        ]) {
            if (snapshot.exists) GLib.file_set_contents(path, snapshot.value);
            else GLib.unlink(path);
        }
        if (hadScenario) GLib.file_set_contents(scenarioPath, originalScenario);
        else GLib.unlink(scenarioPath);
    }
}

async function runSourceScenarioBody({production, window, home, originalRows}) {
    const rowsPath = `${home}/extstream-companion-fixture-populated.json`;
    const statePath = `${home}/extstream-companion-fixture-state`;
    const scenarioPath = `${home}/extstream-companion-source-scenario`;
    const callsPath = `${home}/extstream-companion-source-calls.jsonl`;
    const setScenario = value => GLib.file_set_contents(scenarioPath, `${value}\n`);
    const writeRows = value => GLib.file_set_contents(rowsPath, `${JSON.stringify(value)}\n`);
    const calls = () => GLib.file_test(callsPath, GLib.FileTest.EXISTS)
        ? readText(callsPath).split('\n').filter(Boolean).map(line => JSON.parse(line)) : [];
    const callSummary = () => calls().map(call => call.argv.slice(1).join(' '));
    const callCount = () => calls().length;
    const applyCount = () => calls().filter(call => call.argv[3] === '--apply-json').length;
    const idle = () => !production.busy;
    const refreshDone = () => idle() && production.refreshIdle === 0 && !production.refreshQueued;
    const until = async (description, predicate) => {
        const started = GLib.get_monotonic_time();
        while (!predicate()) {
            if (GLib.get_monotonic_time() - started > TIMEOUT_MS * 1000)
                throw new Error(`timed out waiting for ${description}; busy=${production.busy}; review=${JSON.stringify(production.review)}; status=${JSON.stringify(production.addView.reviewStatus?.get_label?.() ?? '')}; visible=${production.addView.reviewStatus?.get_visible?.()}`);
            await sleep(50);
        }
    };
    const rowTitles = () => production.rowSources.map(row => row.uuid);
    const rowFor = uuid => {
        const index = rowTitles().indexOf(uuid);
        check(index >= 0, `row ${uuid} missing; current rows: ${rowTitles().join('|')}`);
        return production.rows[index];
    };
    const summary = uuid => rowFor(uuid).get_subtitle();
    const setMode = async (uuid, mode) => {
        const value = JSON.parse(readText(rowsPath));
        value.sources.find(row => row.uuid === uuid).mode = mode;
        writeRows(value);
        await refresh();
    };
    const goRoot = async () => {
        if (production.activeSubpage !== null) production.popSubpage();
        await until('root list page', () => production.activeSubpage === null);
    };
    const open = async uuid => {
        if (production.activeSubpage === production.sourceDetailsView.navigationPage && production.selectedSource?.uuid === uuid) return;
        await goRoot();
        rowFor(uuid).emit('activated');
        await until(`details for ${uuid}`, () => production.activeSubpage === production.sourceDetailsView.navigationPage &&
            production.selectedSource?.uuid === uuid);
    };
    const actionButton = action => action === 'notify' ? production.sourceDetailsView.detailNotify
        : action === 'auto' ? production.sourceDetailsView.detailAuto : production.sourceDetailsView.detailRemove;
    const choose = async (uuid, action) => {
        const before = callCount();
        await open(uuid);
        check(action === 'remove' || production.selectedSource?.mode !== action,
            `choose helper requires ${action} mode to be opposite before previewing ${uuid}`);
        actionButton(action).emit('clicked');
        await until(`${action} review for ${uuid}`, () => idle() && production.sourceReview?.uuid === uuid &&
            production.sourceReview.action === action);
        check(callCount() === before + 1, `choosing ${action} for ${uuid} did not issue one preview`);
    };
    const chooseNoop = async (uuid, action) => {
        const before = callCount();
        await open(uuid);
        actionButton(action).emit('clicked');
        await sleep(50);
        check(callCount() === before, `choosing already active ${action} for ${uuid} issued a CLI call`);
        check(production.sourceReview === null && production.sourceDetailsView.sourceReviewStatus.get_visible() &&
            !production.sourceDetailsView.sourceConfirm.get_sensitive() && production.sourceDetailsView.sourceReviewStatus.get_label().includes('Already using'),
            `choosing already active ${action} for ${uuid} did not show no-op feedback`);
    };
    const cancelReview = async () => {
        production.sourceDetailsView.sourceCancel.emit('clicked');
        await until('review cleared', () => idle() && production.sourceReview === null);
    };
    const refresh = async () => {
        // Periodic refresh runs while a detail page is open. Invoke that same
        // production refresh path to exercise stale review invalidation without
        // navigating away and cancelling the review first.
        if (production.activeSubpage === production.sourceDetailsView.navigationPage && production.sourceReview !== null) {
            production.refresh();
            await until('detail source refresh', refreshDone);
            return;
        }
        await goRoot();
        production.overviewView.retry.emit('clicked');
        await until('source refresh', refreshDone);
    };
    const confirm = async (uuid, action, fragments) => {
        const before = applyCount();
        production.sourceDetailsView.sourceConfirm.emit('clicked');
        await until(`${action} apply for ${uuid}`, () => applyCount() === before + 1 && refreshDone());
        check(production.sourceReview === null, `${action} apply left review active`);
        const status = production.sourceDetailsView.sourceReviewStatus.get_label();
        for (const fragment of fragments)
            check(status.includes(fragment), `${uuid} ${action} status lacked ${fragment}; actual status: ${JSON.stringify(status)}`);
    };
    const verifyUncertainPersists = async (uuid, scenario, fragments) => {
        const applyCountBeforeRefresh = applyCount();
        const statusBeforeRefresh = production.sourceDetailsView.sourceReviewStatus.get_label();
        for (const fragment of fragments)
            check(statusBeforeRefresh.includes(fragment), `${uuid} ${scenario} status missing ${fragment}; actual status: ${JSON.stringify(statusBeforeRefresh)}`);
        for (let refreshNumber = 1; refreshNumber <= 2; refreshNumber++) {
            await refresh();
            const statusAfterRefresh = production.sourceDetailsView.sourceReviewStatus.get_label();
            check(production.sourceDetailsView.sourceReviewStatus.get_visible(),
                `${uuid} ${scenario} warning hidden after background refresh ${refreshNumber}; actual status: ${JSON.stringify(statusAfterRefresh)}`);
            for (const fragment of fragments)
                check(statusAfterRefresh.includes(fragment),
                    `${uuid} ${scenario} warning lost ${fragment} after background refresh ${refreshNumber}; actual status: ${JSON.stringify(statusAfterRefresh)}`);
        }
        check(applyCount() === applyCountBeforeRefresh,
            `${uuid} ${scenario} background refresh retried apply: before=${applyCountBeforeRefresh}, after=${applyCount()}`);
    };
    const invalidated = label => {
        check(production.sourceReview === null && !production.sourceDetailsView.sourceConfirm.get_sensitive(), `${label} kept review`);
        check(production.sourceDetailsView.sourceReviewStatus.get_label().includes('Review the action again'), `${label} lacks review-again status`);
    };
    const rowsChanged = (uuid, changes) => {
        const value = JSON.parse(JSON.stringify(originalRows));
        Object.assign(value.sources.find(row => row.uuid === uuid), changes);
        return value;
    };
    const rowsWithout = uuid => ({...originalRows, sources: originalRows.sources.filter(row => row.uuid !== uuid)});

    setScenario('ok');
    GLib.file_set_contents(callsPath, '');
    GLib.file_set_contents(statePath, 'populated\n');
    await refresh();
    check(JSON.stringify(rowTitles()) === JSON.stringify(INITIAL_ROWS), `unexpected initial rows ${rowTitles().join('|')}`);

    // Exercise the production root while a real CLI sources request is pending.
    // The refresh starts with A selected, but the user navigates to B before the
    // response arrives. Reconciliation must observe B through the live root port.
    const rowA = {uuid: 'refresh-a@example.org', url: 'https://github.com/test/refresh-a', mode: 'notify', installed_version: '1.0', available_version: null, state: 'installed', display_name: 'Refresh A'};
    const rowB = {uuid: 'refresh-b@example.org', url: 'https://github.com/test/refresh-b', mode: 'notify', installed_version: '2.0', available_version: null, state: 'installed', display_name: 'Refresh B'};
    writeRows({...originalRows, sources: [rowA, rowB]});
    await refresh();
    await open(rowA.uuid);
    setScenario('delayed-sources');
    const reachedPath = `${home}/extstream-companion-delayed-sources-reached`;
    const releasePath = `${home}/extstream-companion-delayed-sources-release`;
    GLib.unlink(reachedPath);
    GLib.unlink(releasePath);
    const delayedRefresh = production.refresh();
    await until('delayed source rows read', () => GLib.file_test(reachedPath, GLib.FileTest.EXISTS) && production.busy);
    await goRoot();
    await open(rowB.uuid);
    writeRows({...originalRows, sources: [{...rowA}, {...rowB, display_name: 'Refresh B Updated', mode: 'auto', installed_version: '3.0'}]});
    GLib.file_set_contents(releasePath, 'release\n');
    await delayedRefresh;
    check(production.selectedSource?.uuid === rowB.uuid,
        `delayed refresh changed selection from B: ${production.selectedSource?.uuid ?? 'null'}`);
    check(production.sourceDetailsView.navigationPage.get_title() === 'Refresh B Updated' &&
        production.sourceDetailsView.detailSummary.get_title() === 'Refresh B Updated' &&
        production.sourceDetailsView.detailText.get_label() === '3.0 · Automatic updates',
        `delayed refresh did not update B details: ${JSON.stringify({title: production.sourceDetailsView.navigationPage.get_title(), summary: production.sourceDetailsView.detailSummary.get_title(), text: production.sourceDetailsView.detailText.get_label()})}`);
    setScenario('ok');
    await goRoot();
    writeRows(originalRows);
    await refresh();
    check(/^5 tracked extensions?$/.test(production.overviewView.status.get_label()), `populated status: ${production.overviewView.status.get_label()}`);

    // The list stays concise; UUID, URL and versions are only in the source detail expander.
    check(summary(REGISTERED) === 'Registered · Notify me', 'registered summary mismatch');
    check(summary(INSTALLED) === '1.0 · Automatic updates', 'installed summary mismatch');
    check(summary(PENDING).includes('Update ready') && !summary(PENDING).includes('https://') && !summary(PENDING).includes(PENDING),
        'pending list summary exposes technical identity or is not concise');
    check(summary(CONFLICT) === 'Needs attention · Automatic updates', 'conflict summary mismatch');
    check(summary(UNKNOWN) === 'Status unavailable · Notify me', 'unknown summary mismatch');
    for (const uuid of INITIAL_ROWS)
        check(!summary(uuid).includes('https://') && !summary(uuid).includes('Mode:') && !summary(uuid).includes('State:'),
            `${uuid} summary exposes technical details`);
    await open(PENDING);
    check(production.sourceDetailsView.navigationPage.get_title() === 'pending', `unexpected detail title: ${production.sourceDetailsView.navigationPage.get_title()}`);
    check(!production.sourceDetailsView.technicalExpander.get_expanded(), 'technical identity is expanded by default');
    production.sourceDetailsView.technicalExpander.set_expanded(true);
    check(production.sourceDetailsView.technicalText.get_label().includes(`UUID: ${PENDING}`) &&
        production.sourceDetailsView.technicalText.get_label().includes('https://github.com/test/pending') &&
        production.sourceDetailsView.technicalText.get_label().includes('Mode: Notify me') &&
        production.sourceDetailsView.technicalText.get_label().includes('Available version: <b>&opaque</b>'), 'technical identity or pending mode/version is missing from detail');
    production.sourceDetailsView.technicalExpander.set_expanded(false);

    await open(PENDING);
    production.sourceDetailsView.technicalExpander.set_expanded(true);
    await goRoot();
    await open(PENDING);
    check(!production.sourceDetailsView.technicalExpander.get_expanded(), 'fresh source navigation retained expanded technical identity');
    await goRoot();

    await chooseNoop(INSTALLED, 'auto');
    await setMode(INSTALLED, 'notify');

    await choose(INSTALLED, 'auto');
    check(production.sourceDetailsView.sourceConfirm.get_sensitive(), 'verified installed action was unexpectedly restricted');
    check(production.sourceDetailsView.sourceReviewLabel.get_label().length < 180 &&
        production.sourceDetailsView.sourceReviewLabel.get_label().includes('future compatible verified releases'), 'source review summary is not concise');
    production.sourceDetailsView.sourceTechnical.set_expanded(true);
    const reviewText = production.sourceDetailsView.sourceTechnicalText.get_label();
    check(reviewText.includes('Accepted release: <v1>& (ID 791)') && reviewText.includes('Asset ID: 792'),
        'technical review omitted literal release identity');
    check(applyCount() === 0, 'preview mutated the source');
    await cancelReview();
    production.sourceDetailsView.sourceConfirm.emit('clicked');
    await sleep(100);
    check(applyCount() === 0, 'inert confirm after cancellation mutated source');
    await choose(INSTALLED, 'auto');
    await refresh();
    check(production.sourceReview?.uuid === INSTALLED && production.sourceDetailsView.sourceConfirm.get_sensitive(), 'refresh lost valid review');
    check(callCount() === 2, 'refresh issued a new preview');

    writeRows(rowsChanged(INSTALLED, {available_version: '9.9'}));
    await refresh();
    invalidated('changed version');
    check(production.sourceDetailsView.technicalText.get_label().includes('Available version: 9.9'), 'changed row details not refreshed');
    check(callCount() === 2, 'changed version caused a preview on refresh');
    writeRows(originalRows);
    await refresh();
    await setMode(INSTALLED, 'auto');
    await choose(INSTALLED, 'notify');
    writeRows(rowsWithout(INSTALLED));
    await refresh();
    invalidated('missing reviewed target');
    check(!rowTitles().includes(INSTALLED) && rowTitles().length === 4, 'missing target did not update the list');
    check(callCount() === 3, 'missing target caused a preview on refresh');
    writeRows(originalRows);
    await refresh();
    check(JSON.stringify(rowTitles()) === JSON.stringify([REGISTERED, PENDING, CONFLICT, UNKNOWN, INSTALLED]),
        're-added target did not preserve stable list ordering');
    await setMode(INSTALLED, 'notify');
    await choose(INSTALLED, 'auto');
    writeRows(rowsChanged(INSTALLED, {url: 'https://github.com/test/installed-moved'}));
    await refresh();
    invalidated('changed repository URL');
    check(production.sourceDetailsView.technicalText.get_label().includes('installed-moved'), 'changed URL not shown in technical details');
    check(callCount() === 4, 'changed URL caused a preview on refresh');
    writeRows(originalRows);
    await refresh();

    await setMode(INSTALLED, 'auto');
    await choose(INSTALLED, 'notify');
    await choose(REGISTERED, 'remove');
    check(production.sourceReview.uuid === REGISTERED, 'opening another detail retained the prior review');
    await cancelReview();
    await choose(PENDING, 'auto');
    check(!production.sourceDetailsView.sourceConfirm.get_sensitive() && production.sourceDetailsView.sourceReviewLabel.get_label().length < 180,
        'pending automatic mode was not explicitly restricted');
    check(production.sourceDetailsView.sourceReviewStatus.get_visible() &&
        JSON.stringify(production.sourceDetailsView.sourceReviewStatus.get_label().split('\n')) === JSON.stringify([
            'Pending delivery must finish before this change can be made.',
            'A verified installed baseline is required before automatic delivery can be enabled.',
        ]), 'pending restrictions were not explained before technical details');
    check(production.sourceDetailsView.sourceTechnicalText.get_label().includes(
        'Restrictions: - pending delivery blocks automatic mode\n- automatic mode requires a verified installed baseline'),
        'pending restriction reasons missing from technical review');
    const beforeRestricted = applyCount();
    production.sourceDetailsView.sourceConfirm.emit('clicked');
    await sleep(50);
    check(applyCount() === beforeRestricted, 'restricted confirm mutated pending source');
    await choose(PENDING, 'remove');
    check(!production.sourceDetailsView.sourceConfirm.get_sensitive(), 'pending remove was not restricted');
    await chooseNoop(PENDING, 'notify');
    await setMode(PENDING, 'auto');
    await choose(PENDING, 'notify');
    check(production.sourceDetailsView.sourceConfirm.get_sensitive(), 'pending notify was restricted');
    await confirm(PENDING, 'notify', ['Notify mode set']);
    check(summary(PENDING).includes('Update ready'), 'pending notify lost its concise status');
    check(production.sourceDetailsView.sourceReviewStatus.get_visible() && production.sourceDetailsView.sourceReviewStatus.get_label().includes('Notify mode set'),
        'pending action feedback disappeared after refresh');
    await chooseNoop(PENDING, 'notify');

    await choose(REGISTERED, 'auto');
    check(!production.sourceDetailsView.sourceConfirm.get_sensitive() && production.sourceDetailsView.sourceTechnicalText.get_label().includes('verified installed baseline'),
        'registered automatic mode was not restricted by missing baseline');
    const beforeBaseline = applyCount();
    production.sourceDetailsView.sourceConfirm.emit('clicked');
    await sleep(50);
    check(applyCount() === beforeBaseline, 'restricted baseline confirm mutated source');
    await cancelReview();

    await setMode(INSTALLED, 'auto');
    await choose(INSTALLED, 'notify');
    await confirm(INSTALLED, 'notify', ['Notify mode set']);
    check(summary(INSTALLED).includes('Notify me'), 'notify confirm did not refresh target');
    check(production.sourceDetailsView.sourceReviewStatus.get_visible() && production.sourceDetailsView.sourceReviewStatus.get_label().includes('Notify mode set'),
        'successful mode feedback disappeared after refresh');
    check(production.sourceDetailsView.sourceReviewStatus.get_label().includes('for installed.') &&
        !production.sourceDetailsView.sourceReviewStatus.get_label().includes(INSTALLED),
        'successful mode feedback did not use the compact source title');
    await choose(INSTALLED, 'auto');
    await confirm(INSTALLED, 'auto', ['Automatic mode set']);
    check(summary(INSTALLED).includes('Automatic updates') && rowTitles().length === 5, 'automatic confirm did not refresh target');
    // Exercise the final-row removal path: empty guidance and the immediate result
    // must both remain visible when the action's own refresh leaves no rows.
    writeRows({...originalRows, sources: originalRows.sources.filter(row => row.uuid === CONFLICT)});
    await refresh();
    await choose(CONFLICT, 'remove');
    await confirm(CONFLICT, 'remove', ['Tracking stopped; installed files kept']);
    check(rowTitles().length === 0 && production.overviewView.emptyGuidance.get_visible() &&
        production.overviewView.emptyGuidance.get_label().includes('No tracked extensions yet'), 'final removal did not show empty guidance');
    check(production.overviewView.status.get_visible() && production.overviewView.status.get_label().includes('Tracking stopped; installed files kept'),
        'remove confirmation disappeared beside the empty guidance');
    check(production.overviewView.status.get_label().includes('for conflict.') && !production.overviewView.status.get_label().includes(CONFLICT),
        'overview action feedback did not use the compact source title');
    writeRows(rowsWithout(CONFLICT));
    await refresh();
    check(rowTitles().length === 4 && !production.overviewView.emptyGuidance.get_visible(), 'repopulated list retained empty guidance');
    check(!production.overviewView.status.get_label().includes('Tracking stopped; installed files kept'),
        'unrelated list change retained stale removal feedback');

    await chooseNoop(UNKNOWN, 'notify');
    await setMode(UNKNOWN, 'auto');
    await choose(UNKNOWN, 'notify');
    setScenario('identity-refused');
    await confirm(UNKNOWN, 'notify', ['Do not retry automatically', 'fixture changed identity refusal']);
    check(production.sourceDetailsView.sourceReviewStatus.get_visible() &&
        production.sourceDetailsView.sourceReviewStatus.get_label().includes('fixture changed identity refusal'),
        'identity refusal feedback disappeared after refresh');
    check(rowTitles().includes(UNKNOWN), 'identity refusal removed source');
    await verifyUncertainPersists(UNKNOWN, 'identity-refused', ['Do not retry automatically', 'fixture changed identity refusal']);
    await setMode(PENDING, 'auto');
    await choose(PENDING, 'notify');
    setScenario('malformed-result');
    await confirm(PENDING, 'notify', ['Do not retry automatically', 'malformed JSON']);
    check(production.sourceDetailsView.sourceReviewStatus.get_visible() && production.sourceDetailsView.sourceReviewStatus.get_label().includes('malformed JSON'),
        'malformed result feedback disappeared after refresh');
    check(rowTitles().length === 4, 'malformed result changed retained row count');
    await verifyUncertainPersists(PENDING, 'malformed-result', ['Do not retry automatically', 'malformed JSON']);
    await choose(INSTALLED, 'notify');
    setScenario('misidentified-result');
    await confirm(INSTALLED, 'notify', ['mismatched source action result', 'Do not retry automatically']);
    check(production.sourceDetailsView.sourceReviewStatus.get_visible() &&
        production.sourceDetailsView.sourceReviewStatus.get_label().includes('mismatched source action result'),
        'misidentified result feedback disappeared after refresh');
    check(summary(INSTALLED).includes('Notify me'), 'misidentified result changed actual state');
    await verifyUncertainPersists(INSTALLED, 'misidentified-result', ['mismatched source action result', 'Do not retry automatically']);

    await choose(INSTALLED, 'auto');
    setScenario('slow-apply');
    const slowBefore = applyCount();
    production.sourceDetailsView.sourceConfirm.emit('clicked');
    check(production.busy && window.get_deletable() === false, 'slow apply left native close enabled');
    check(!production.sourceDetailsView.sourceCancel.get_sensitive() && !production.sourceDetailsView.sourceConfirm.get_sensitive(), 'slow apply controls remained active');
    production.sourceDetailsView.sourceConfirm.emit('clicked');
    await until('slow apply to settle', refreshDone);
    check(applyCount() === slowBefore + 1 && window.get_deletable() === true, 'slow apply duplicated or did not restore close');
    check(summary(INSTALLED).includes('Automatic updates'), 'slow apply did not refresh target');
    await choose(INSTALLED, 'remove');
    setScenario('uncertain-exit');
    await confirm(INSTALLED, 'remove', ['Do not retry automatically', 'outcome may be uncertain']);
    await verifyUncertainPersists(INSTALLED, 'uncertain-exit', ['Do not retry automatically', 'outcome may be uncertain']);
    await sleep(300);
    check(applyCount() === 9 && rowTitles().join('|') === `${REGISTERED}|${PENDING}|${UNKNOWN}`,
        'uncertain apply was retried or list did not reflect outcome');

    check(JSON.stringify(callSummary()) === JSON.stringify(EXPECTED_CALLS), `source call sequence mismatch: ${callSummary().join(' | ')}`);
    for (const call of calls().filter(item => item.argv[3] === '--apply-json')) {
        const preview = calls().filter(item => item.argv[3] === '--preview-json' &&
            item.argv[1] === call.argv[1] && item.argv[2] === call.argv[2]).at(-1);
        check(preview && sameJson(call.stdin, preview.stdout), `apply stdin was not reviewed preview for ${call.argv[1]}`);
    }
    // A link opens the same reviewed Add page, and never starts a preview or
    // apply until the user presses the existing controls.
    await goRoot();
    const beforeLink = callCount();
    const applyCountPath = `${home}/extstream-companion-apply-count`;
    const installApplyCount = () => {
        if (!GLib.file_test(applyCountPath, GLib.FileTest.EXISTS)) return 0;
        const [ok, bytes] = GLib.file_get_contents(applyCountPath);
        check(ok, 'cannot read install apply count');
        return Number(new TextDecoder().decode(bytes).trim());
    };
    const applyBeforeLink = installApplyCount();
    const argvBeforeLink = optionalSnapshot(`${home}/extstream-companion-ui-argv`);
    const stdinBeforeLink = optionalSnapshot(`${home}/extstream-companion-ui-stdin`);
    GLib.file_set_contents(`${home}/extstream-companion-fixture-scenario`, 'success\n');
    const linkPreview = {
        format: 'extstream-companion-install-preview', version: 1,
        repository_url: LINK_URL, repository_id: '987', owner_id: '654',
        uuid: 'literal@example.org', display_name: '<link name>&',
        release_tag: '<link-v1>&', release_id: '989', asset_name: 'link-asset.zip', asset_id: '990',
        digest: `sha256:${'b'.repeat(64)}`, gnome_major: 51,
        registered_only: false, existing_mode: null, available_modes: ['notify', 'auto'],
    };
    GLib.file_set_contents(`${home}/extstream-companion-preview.json`, JSON.stringify(linkPreview));
    check(dispatchInstallUri(LINK_URI, production) === LINK_URL,
        'valid link did not dispatch its canonical GitHub repository');
    check(production.addView.url.get_text() === LINK_URL &&
        production.activeSubpage === production.addView.navigationPage && callCount() === beforeLink,
        'link did not prefill the Add page or started network/state work');
    const canceledState = readText(statePath);
    production.overviewView.cancelButton.emit('clicked');
    await goRoot();
    check(readText(statePath) === canceledState && production.addView.url.get_text() === LINK_URL && callCount() === beforeLink &&
        installApplyCount() === applyBeforeLink &&
        JSON.stringify(optionalSnapshot(`${home}/extstream-companion-ui-argv`)) === JSON.stringify(argvBeforeLink) &&
        JSON.stringify(optionalSnapshot(`${home}/extstream-companion-ui-stdin`)) === JSON.stringify(stdinBeforeLink),
        'canceling link entry started a CLI operation or changed the target');
    setScenario('success');
    await dispatchInstallUri('extstream://install/github/link-prototype/first', production);
    const refusedSecond = dispatchInstallUri('extstream://install/github/link-prototype/second', production);
    check(refusedSecond === 'https://github.com/link-prototype/second' &&
        production.addView.url.get_text() === 'https://github.com/link-prototype/first' &&
        production.addView.reviewStatus.get_label().includes('Another Extstream review is active') && callCount() === beforeLink,
        'second link overwrote an active preview target or started CLI work');
    production.addView.cancelReviewButton.emit('clicked');
    await goRoot();

    await dispatchInstallUri(LINK_URI, production);
    check(installApplyCount() === applyBeforeLink, 'link dispatch applied a source before user review');
    production.addView.previewButton.emit('clicked');
    await until('link-prefilled release preview', () => !production.busy && production.review !== null);
    const previewArgv = readText(`${home}/extstream-companion-ui-argv`);
    check(previewArgv === `install\n${LINK_URL}\n--preview-json\n`, `link preview argv mismatch: ${JSON.stringify(previewArgv)}`);
    check(production.review.repository_url === LINK_URL &&
        !production.addView.applyButton.get_sensitive() && installApplyCount() === applyBeforeLink,
        'link preview changed source identity or enabled apply without an explicit mode');
    production.addView.notifyChoice.set_active(true);
    const reviewedLinkPreview = JSON.stringify(production.review);
    production.addView.applyButton.emit('clicked');
    await until('link install apply to finish', () => installApplyCount() === applyBeforeLink + 1 && !production.busy);
    const applyArgv = readText(`${home}/extstream-companion-ui-argv`);
    const applyStdin = readText(`${home}/extstream-companion-ui-stdin`);
    check(applyArgv === `install\n${LINK_URL}\n--apply-json\nnotify\n`, `link apply argv mismatch: ${JSON.stringify(applyArgv)}`);
    check(sameJson(applyStdin, reviewedLinkPreview), 'link apply stdin was not the exact reviewed preview');
    await until('explicit apply from link review', () => !production.busy && production.review === null &&
        installApplyCount() === applyBeforeLink + 1);
    const installedState = readText(`${home}/extstream-companion-fixture-state`).trim();
    check(installedState === 'applied:notify', 'link review did not apply the explicit notify mode');
    return callSummary().length;
}
