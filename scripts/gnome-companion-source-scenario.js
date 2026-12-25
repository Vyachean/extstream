// Test-only scenario for the native source-action controls. It is shared by the
// GNOME registered-source fixture and the local GTK harness; it drives the real
// production preferences object and asserts exact fixture call sequences.
import GLib from 'gi://GLib';

// Dropdown indexes from SOURCE_ACTION_CHOICES in companion/prefs.js.
const ACTION_INDEX = {notify: 1, auto: 2, remove: 3};
const TIMEOUT_MS = 20_000;
const REGISTERED = 'registered@example.org';
const INSTALLED = 'installed@example.org';
const PENDING = 'pending@example.org';
const CONFLICT = 'conflict@example.org';
const UNKNOWN = 'unknown@example.org';
const INITIAL_ROWS = [REGISTERED, INSTALLED, PENDING, CONFLICT, UNKNOWN];
// Automatic mode is only reviewed for the verified installed row, which the CLI
// fixture accepts; registered and unknown rows are restricted by the backend.
const EXPECTED_CALLS = [
    `${INSTALLED} auto --preview-json`,
    `${INSTALLED} auto --preview-json`,
    `${INSTALLED} notify --preview-json`,
    `${INSTALLED} auto --preview-json`,
    `${INSTALLED} notify --preview-json`,
    `${REGISTERED} remove --preview-json`,
    `${PENDING} auto --preview-json`,
    `${PENDING} remove --preview-json`,
    `${PENDING} notify --preview-json`,
    `${PENDING} notify --apply-json`,
    `${REGISTERED} auto --preview-json`,
    `${INSTALLED} notify --preview-json`,
    `${INSTALLED} notify --apply-json`,
    `${INSTALLED} auto --preview-json`,
    `${INSTALLED} auto --apply-json`,
    `${CONFLICT} remove --preview-json`,
    `${CONFLICT} remove --apply-json`,
    `${UNKNOWN} notify --preview-json`,
    `${UNKNOWN} notify --apply-json`,
    `${PENDING} notify --preview-json`,
    `${PENDING} notify --apply-json`,
    `${INSTALLED} notify --preview-json`,
    `${INSTALLED} notify --apply-json`,
    `${INSTALLED} auto --preview-json`,
    `${INSTALLED} auto --apply-json`,
    `${INSTALLED} remove --preview-json`,
    `${INSTALLED} remove --apply-json`,
];

function sleep(ms) {
    return new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
        resolve();
        return GLib.SOURCE_REMOVE;
    }));
}
function check(condition, message) {
    if (!condition) throw new Error(message);
}
function readText(path) {
    const [ok, bytes] = GLib.file_get_contents(path);
    check(ok, `cannot read ${path}`);
    return new TextDecoder().decode(bytes);
}
function sameJson(left, right) {
    return JSON.stringify(JSON.parse(left)) === JSON.stringify(JSON.parse(right));
}

export async function runSourceScenario({production, window, home}) {
    const rowsPath = `${home}/extstream-companion-fixture-populated.json`;
    const statePath = `${home}/extstream-companion-fixture-state`;
    const scenarioPath = `${home}/extstream-companion-source-scenario`;
    const callsPath = `${home}/extstream-companion-source-calls.jsonl`;
    const originalRows = JSON.parse(readText(rowsPath));
    const setScenario = value => GLib.file_set_contents(scenarioPath, `${value}\n`);
    const writeRows = data => GLib.file_set_contents(rowsPath, `${JSON.stringify(data)}\n`);
    const restoreRows = async () => {
        writeRows(originalRows);
        await refresh();
    };
    // Copies of the original snapshot with one row changed or removed, for refresh invalidation.
    const rowsChanged = (uuid, changes) => {
        const data = JSON.parse(JSON.stringify(originalRows));
        Object.assign(data.sources.find(item => item.uuid === uuid), changes);
        return data;
    };
    const rowsWithout = uuid => ({...originalRows, sources: originalRows.sources.filter(item => item.uuid !== uuid)});
    const calls = () => GLib.file_test(callsPath, GLib.FileTest.EXISTS)
        ? readText(callsPath).split('\n').filter(Boolean).map(line => JSON.parse(line))
        : [];
    const callSummary = () => calls().map(call => call.argv.slice(1).join(' '));
    const callCount = () => calls().length;
    const applyCount = () => calls().filter(call => call.argv[3] === '--apply-json').length;
    const idle = () => !production._busy;
    const until = async (description, predicate) => {
        const started = GLib.get_monotonic_time();
        while (!predicate()) {
            if (GLib.get_monotonic_time() - started > TIMEOUT_MS * 1000) throw new Error(`timed out waiting for ${description}`);
            await sleep(50);
        }
    };
    const rowTitles = () => production._rows.map(row => row.get_title());
    const dropdownFor = uuid => {
        const index = rowTitles().indexOf(uuid);
        check(index >= 0, `row ${uuid} is missing`);
        return production._dropdowns[index];
    };
    const subtitleFor = uuid => production._rows[rowTitles().indexOf(uuid)].get_subtitle();
    const refreshDone = () => idle() && production._refreshIdle === 0 && !production._refreshQueued;
    const refresh = async () => {
        production._retry.emit('clicked');
        await until('refresh', refreshDone);
    };
    const choose = async (uuid, action) => {
        const before = callCount();
        dropdownFor(uuid).set_selected(ACTION_INDEX[action]);
        await until(`${action} review for ${uuid}`, () => idle() && production._sourceReview !== null &&
            production._sourceReview.uuid === uuid && production._sourceReview.action === action);
        check(callCount() === before + 1, `choosing ${action} for ${uuid} did not issue exactly one preview`);
    };
    const cancelReview = async () => {
        production._sourceCancel.emit('clicked');
        await until('review cleared', () => idle() && production._sourceReview === null);
    };
    // Confirm, wait for exactly one apply and the following refresh, then check the status fragments.
    const confirm = async (uuid, action, fragments) => {
        const before = applyCount();
        production._sourceConfirm.emit('clicked');
        await until(`${action} apply for ${uuid}`, () => applyCount() === before + 1 && refreshDone());
        check(production._sourceReview === null, `${action} apply left the review active`);
        check(!production._sourceConfirm.get_sensitive(), `${action} apply left confirm enabled`);
        for (const fragment of fragments) check(production._sourceReviewStatus.get_label().includes(fragment), `${action} status lacked "${fragment}"`);
    };
    // A refresh that invalidates a review must clear it, select nothing and never retarget it.
    const invalidated = label => {
        check(production._sourceReview === null && !production._sourceConfirm.get_sensitive(), `${label} kept its review`);
        check(production._dropdowns.every(dropdown => dropdown.get_selected() === 0), `${label} left a stale selection`);
        check(production._sourceReviewStatus.get_label().includes('Review the action again'), `${label} status is not a review-again message`);
    };

    setScenario('ok');
    GLib.file_set_contents(callsPath, '');
    GLib.file_set_contents(statePath, 'populated\n');
    await refresh();
    check(JSON.stringify(rowTitles()) === JSON.stringify(INITIAL_ROWS), `unexpected initial rows ${rowTitles().join('|')}`);
    check(production._status.get_label() === '5 tracked extensions', 'populated status mismatch');

    // Choice produces a review only; no mutation is issued. Installed is the verified baseline.
    await choose(INSTALLED, 'auto');
    const reviewText = production._sourceReviewLabel.get_label();
    check(production._sourceConfirm.get_sensitive(), 'unrestricted review did not enable confirm');
    check(reviewText.includes('Action: Apply automatically') && reviewText.includes('Accepted release: <v1>& (ID 791)') && reviewText.includes('Asset ID: 792'),
        'review text lacked the literal release identity');
    check(applyCount() === 0, 'choosing a source action mutated the source');

    // Cancel clears the review; an inert confirm after cancel cannot mutate or re-enable.
    await cancelReview();
    check(dropdownFor(INSTALLED).get_selected() === 0 && !production._sourceConfirm.get_sensitive(), 'cancel left selection or confirm enabled');
    production._sourceConfirm.emit('clicked');
    await sleep(100);
    check(applyCount() === 0, 'inert confirm after cancel mutated the source');
    await choose(INSTALLED, 'auto');

    // Refresh rebinds the reviewed row without a new preview.
    await refresh();
    const reviewedDropdown = dropdownFor(INSTALLED);
    check(production._sourceReviewDropdown === reviewedDropdown, 'review still points at the disposed dropdown');
    check(reviewedDropdown.get_selected() === ACTION_INDEX.auto && production._sourceConfirm.get_sensitive(), 'refresh lost reviewed action or confirm');
    check(production._dropdowns.filter((_, index) => rowTitles()[index] !== INSTALLED).every(dropdown => dropdown.get_selected() === 0), 'refresh selected an unreviewed row');
    check(callCount() === 2, 'refresh issued a new preview');

    // A changed available version invalidates the review instead of retargeting it.
    writeRows(rowsChanged(INSTALLED, {available_version: '9.9'}));
    await refresh();
    invalidated('changed version');
    check(subtitleFor(INSTALLED).includes('Available version: 9.9'), 'changed row was not refreshed');
    check(callCount() === 2, 'changed version issued a preview on refresh');
    await restoreRows();

    // A genuinely missing reviewed target invalidates the review and does not retarget it.
    await choose(INSTALLED, 'notify');
    writeRows(rowsWithout(INSTALLED));
    await refresh();
    invalidated('missing reviewed target');
    check(!rowTitles().includes(INSTALLED) && rowTitles().length === 4, `missing target left rows ${rowTitles().join('|')}`);
    check(callCount() === 3, 'missing reviewed target issued a preview on refresh');
    await restoreRows();
    check(rowTitles().length === 5, 'restoring the missing target did not restore the rows');

    // A changed repository URL invalidates the review too, not only a changed version.
    await choose(INSTALLED, 'auto');
    writeRows(rowsChanged(INSTALLED, {url: 'https://github.com/test/installed-moved'}));
    await refresh();
    invalidated('changed repository URL');
    check(subtitleFor(INSTALLED).includes('URL: https://github.com/test/installed-moved'), 'changed URL row was not refreshed');
    check(callCount() === 4, 'changed URL issued a preview on refresh');
    await restoreRows();
    check(subtitleFor(INSTALLED).includes('URL: https://github.com/test/installed'), 'restored URL row was not refreshed');

    // Switching rows or actions replaces the single review and resets the old row choice.
    await choose(INSTALLED, 'notify');
    await choose(REGISTERED, 'remove');
    check(production._sourceReview.uuid === REGISTERED && production._sourceReviewDropdown === dropdownFor(REGISTERED), 'row switch kept the old review');
    check(dropdownFor(INSTALLED).get_selected() === 0, 'row switch left the previous row selected');
    await cancelReview();

    // Restrictions: pending auto/remove are refused; pending notify is allowed.
    await choose(PENDING, 'auto');
    check(!production._sourceConfirm.get_sensitive() && production._sourceReviewStatus.get_label().includes('restricts'), 'pending auto was not restricted');
    check(production._sourceReviewLabel.get_label().includes('pending delivery blocks automatic mode'), 'pending auto restriction text missing');
    check(subtitleFor(PENDING).includes('<b>&opaque</b>'), 'opaque pending row text was altered');
    production._sourceConfirm.emit('clicked');
    await sleep(50);
    check(applyCount() === 0, 'restricted confirm mutated the source');
    await choose(PENDING, 'remove');
    check(!production._sourceConfirm.get_sensitive(), 'pending remove was not restricted');
    await choose(PENDING, 'notify');
    check(production._sourceConfirm.get_sensitive(), 'pending notify was restricted');
    await confirm(PENDING, 'notify', ['Notify mode set for pending@example.org']);
    check(subtitleFor(PENDING).includes('Mode: notify'), 'pending notify changed the mode');

    // No verified baseline restricts automatic mode for a registered row with no pending delivery.
    await choose(REGISTERED, 'auto');
    check(!production._sourceConfirm.get_sensitive() && production._sourceReviewLabel.get_label().includes('automatic mode requires a verified installed baseline'),
        'registered auto was not restricted by the missing verified baseline');
    const beforeBaselineRefusal = applyCount();
    production._sourceConfirm.emit('clicked');
    await sleep(50);
    check(applyCount() === beforeBaselineRefusal, 'restricted baseline confirm mutated the source');
    await cancelReview();

    // Explicit confirms for notify, automatic and remove each refresh the correct target.
    await choose(INSTALLED, 'notify');
    await confirm(INSTALLED, 'notify', ['Notify mode set for installed@example.org']);
    check(subtitleFor(INSTALLED).includes('Mode: notify'), 'notify confirm did not refresh the correct target');
    await choose(INSTALLED, 'auto');
    await confirm(INSTALLED, 'auto', ['Automatic mode set for installed@example.org']);
    check(subtitleFor(INSTALLED).includes('Mode: auto') && rowTitles().length === 5, 'auto confirm did not refresh the correct target');
    await choose(CONFLICT, 'remove');
    await confirm(CONFLICT, 'remove', ['Tracking stopped; installed files kept for conflict@example.org']);
    check(JSON.stringify(rowTitles()) === JSON.stringify([REGISTERED, INSTALLED, PENDING, UNKNOWN]), 'remove did not refresh the row count');

    // Identity refusal: no mutation, rows retained, no automatic retry.
    await choose(UNKNOWN, 'notify');
    setScenario('identity-refused');
    await confirm(UNKNOWN, 'notify', ['Do not retry automatically', 'fixture changed identity refusal']);
    check(subtitleFor(UNKNOWN).includes('Mode: notify') && rowTitles().length === 4, 'identity refusal changed rows');

    // Malformed result after mutation.
    await choose(PENDING, 'notify');
    setScenario('malformed-result');
    await confirm(PENDING, 'notify', ['Do not retry automatically', 'malformed JSON']);
    check(rowTitles().length === 4, 'malformed result changed the retained row count');

    // Misidentified result after mutation, on the verified installed row.
    await choose(INSTALLED, 'notify');
    setScenario('misidentified-result');
    await confirm(INSTALLED, 'notify', ['mismatched source action result', 'Do not retry automatically']);
    check(subtitleFor(INSTALLED).includes('Mode: notify'), 'misidentified result did not refresh the actual state');

    // Slow automatic apply on the verified installed row: native close is disabled, controls are inert, and a duplicate confirm is suppressed.
    await choose(INSTALLED, 'auto');
    setScenario('slow-apply');
    const slowBefore = applyCount();
    production._sourceConfirm.emit('clicked');
    check(production._busy && window.get_deletable() === false, 'slow source apply left native close enabled');
    check(!production._cancelButton.get_sensitive() && !production._sourceConfirm.get_sensitive() && !dropdownFor(INSTALLED).get_sensitive(),
        'slow source apply left controls active');
    production._sourceConfirm.emit('clicked');
    await until('slow source apply to settle', refreshDone);
    check(applyCount() === slowBefore + 1, 'duplicate confirm invoked a second source apply');
    check(window.get_deletable() === true, 'slow source apply did not restore native close');
    check(subtitleFor(INSTALLED).includes('Mode: auto'), 'slow source apply did not refresh the target');

    // Uncertain exit after mutation, last so that the verified row remains available for the earlier cases.
    await choose(INSTALLED, 'remove');
    setScenario('uncertain-exit');
    const uncertainApplies = applyCount() + 1;
    await confirm(INSTALLED, 'remove', ['Do not retry automatically', 'outcome may be uncertain']);
    await sleep(300);
    check(applyCount() === uncertainApplies && rowTitles().join('|') === `${REGISTERED}|${PENDING}|${UNKNOWN}`,
        'uncertain apply was retried or the refresh did not reflect the outcome');

    // Exact fixture contract: argv, stdin/stdout pairing and every call count.
    check(JSON.stringify(callSummary()) === JSON.stringify(EXPECTED_CALLS), `source call sequence mismatch: ${callSummary().join(' | ')}`);
    for (const call of calls().filter(item => item.argv[3] === '--apply-json')) {
        const preview = calls().filter(item => item.argv[3] === '--preview-json' && item.argv[1] === call.argv[1] && item.argv[2] === call.argv[2]).at(-1);
        check(preview && sameJson(call.stdin, preview.stdout), `apply stdin was not the reviewed preview for ${call.argv[1]}`);
    }
    return callSummary().length;
}
