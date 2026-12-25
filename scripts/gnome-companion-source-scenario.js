// Test-only scenario for the native source-action controls. It is shared by the
// GNOME registered-source fixture and the local GTK harness; it drives the real
// production preferences object and asserts exact fixture call sequences.
import GLib from 'gi://GLib';

// Dropdown indexes from SOURCE_ACTION_CHOICES in companion/prefs.js.
const ACTION_INDEX = {notify: 1, auto: 2, remove: 3};
const TIMEOUT_MS = 20_000;
const INITIAL_ROWS = ['registered@example.org', 'installed@example.org', 'pending@example.org', 'conflict@example.org', 'unknown@example.org'];
const EXPECTED_CALLS = [
    'registered@example.org auto --preview-json',
    'registered@example.org auto --preview-json',
    'installed@example.org notify --preview-json',
    'registered@example.org remove --preview-json',
    'pending@example.org auto --preview-json',
    'pending@example.org remove --preview-json',
    'pending@example.org notify --preview-json',
    'pending@example.org notify --apply-json',
    'registered@example.org auto --preview-json',
    'registered@example.org auto --apply-json',
    'installed@example.org notify --preview-json',
    'installed@example.org notify --apply-json',
    'conflict@example.org remove --preview-json',
    'conflict@example.org remove --apply-json',
    'unknown@example.org auto --preview-json',
    'unknown@example.org auto --apply-json',
    'installed@example.org remove --preview-json',
    'installed@example.org remove --apply-json',
    'pending@example.org notify --preview-json',
    'pending@example.org notify --apply-json',
    'registered@example.org notify --preview-json',
    'registered@example.org notify --apply-json',
    'unknown@example.org auto --preview-json',
    'unknown@example.org auto --apply-json',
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
    const calls = () => GLib.file_test(callsPath, GLib.FileTest.EXISTS)
        ? readText(callsPath).split('\n').filter(Boolean).map(line => JSON.parse(line))
        : [];
    const callSummary = () => calls().map(call => call.argv.slice(1).join(' '));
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
        const before = calls().length;
        dropdownFor(uuid).set_selected(ACTION_INDEX[action]);
        await until(`${action} review for ${uuid}`, () => idle() && production._sourceReview !== null &&
            production._sourceReview.uuid === uuid && production._sourceReview.action === action);
        check(calls().length === before + 1, `choosing ${action} for ${uuid} did not issue exactly one preview`);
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

    setScenario('ok');
    GLib.file_set_contents(callsPath, '');
    GLib.file_set_contents(statePath, 'populated\n');
    await refresh();
    check(JSON.stringify(rowTitles()) === JSON.stringify(INITIAL_ROWS), `unexpected initial rows ${rowTitles().join('|')}`);
    check(production._status.get_label() === '5 tracked extensions', 'populated status mismatch');

    // Choice produces a review only; no mutation is issued.
    await choose('registered@example.org', 'auto');
    const reviewText = production._sourceReviewLabel.get_label();
    check(production._sourceConfirm.get_sensitive(), 'unrestricted review did not enable confirm');
    check(reviewText.includes('Action: Apply automatically') && reviewText.includes('Accepted release: <v1>& (ID 791)') && reviewText.includes('Asset ID: 792'),
        'review text lacked the literal release identity');
    check(applyCount() === 0, 'choosing a source action mutated the source');

    // Cancel clears the review; an inert confirm after cancel cannot mutate or re-enable.
    await cancelReview();
    check(dropdownFor('registered@example.org').get_selected() === 0 && !production._sourceConfirm.get_sensitive(), 'cancel left selection or confirm enabled');
    production._sourceConfirm.emit('clicked');
    await sleep(100);
    check(applyCount() === 0, 'inert confirm after cancel mutated the source');
    await choose('registered@example.org', 'auto');

    // Refresh rebinds the reviewed row without a new preview.
    await refresh();
    const reviewedDropdown = dropdownFor('registered@example.org');
    check(production._sourceReviewDropdown === reviewedDropdown, 'review still points at the disposed dropdown');
    check(reviewedDropdown.get_selected() === ACTION_INDEX.auto && production._sourceConfirm.get_sensitive(), 'refresh lost reviewed action or confirm');
    check(production._dropdowns.slice(1).every(dropdown => dropdown.get_selected() === 0), 'refresh selected an unreviewed row');
    check(calls().length === 2, 'refresh issued a new preview');

    // A changed source snapshot invalidates the review instead of retargeting it.
    const changed = JSON.parse(JSON.stringify(originalRows));
    changed.sources[0].available_version = '9.9';
    writeRows(changed);
    await refresh();
    check(production._sourceReview === null && !production._sourceConfirm.get_sensitive(), 'changed source kept its review');
    check(production._dropdowns.every(dropdown => dropdown.get_selected() === 0), 'changed source left a stale selection');
    check(production._sourceReviewStatus.get_label().includes('Review the action again'), 'changed source status is not a review-again message');
    check(subtitleFor('registered@example.org').includes('Available version: 9.9'), 'changed row was not refreshed');
    check(calls().length === 2, 'changed source issued a preview on refresh');

    // Switching rows or actions replaces the single review and resets the old row choice.
    await choose('installed@example.org', 'notify');
    await choose('registered@example.org', 'remove');
    check(production._sourceReview.uuid === 'registered@example.org' && production._sourceReviewDropdown === dropdownFor('registered@example.org'), 'row switch kept the old review');
    check(dropdownFor('installed@example.org').get_selected() === 0, 'row switch left the previous row selected');
    await cancelReview();

    // Restrictions: pending auto/remove are refused; notify is allowed.
    await choose('pending@example.org', 'auto');
    check(!production._sourceConfirm.get_sensitive() && production._sourceReviewStatus.get_label().includes('restricts'), 'pending auto was not restricted');
    check(subtitleFor('pending@example.org').includes('<b>&opaque</b>'), 'opaque pending row text was altered');
    production._sourceConfirm.emit('clicked');
    await sleep(50);
    check(applyCount() === 0, 'restricted confirm mutated the source');
    await choose('pending@example.org', 'remove');
    check(!production._sourceConfirm.get_sensitive(), 'pending remove was not restricted');
    await choose('pending@example.org', 'notify');
    check(production._sourceConfirm.get_sensitive(), 'pending notify was restricted');
    await confirm('pending@example.org', 'notify', ['Notify mode set for pending@example.org']);
    check(subtitleFor('pending@example.org').includes('Mode: notify'), 'pending notify changed the mode');

    // Explicit confirms for auto, notify and remove each refresh the correct target.
    await choose('registered@example.org', 'auto');
    await confirm('registered@example.org', 'auto', ['Automatic mode set for registered@example.org']);
    check(subtitleFor('registered@example.org').includes('Mode: auto') && rowTitles().length === 5, 'auto confirm did not refresh the correct target');
    await choose('installed@example.org', 'notify');
    await confirm('installed@example.org', 'notify', ['Notify mode set for installed@example.org']);
    check(subtitleFor('installed@example.org').includes('Mode: notify'), 'notify confirm did not refresh the correct target');
    await choose('conflict@example.org', 'remove');
    await confirm('conflict@example.org', 'remove', ['Tracking stopped; installed files kept for conflict@example.org']);
    check(JSON.stringify(rowTitles()) === JSON.stringify(['registered@example.org', 'installed@example.org', 'pending@example.org', 'unknown@example.org']), 'remove did not refresh the row count');

    // Identity refusal: no mutation, rows retained, no automatic retry.
    await choose('unknown@example.org', 'auto');
    setScenario('identity-refused');
    await confirm('unknown@example.org', 'auto', ['Do not retry automatically', 'fixture changed identity refusal']);
    check(subtitleFor('unknown@example.org').includes('Mode: notify') && rowTitles().length === 4, 'identity refusal changed rows');

    // Uncertain exit after mutation: outcome is reported, the refresh reads the truth, and nothing retries.
    await choose('installed@example.org', 'remove');
    setScenario('uncertain-exit');
    const uncertainApplies = applyCount() + 1;
    await confirm('installed@example.org', 'remove', ['Do not retry automatically', 'outcome may be uncertain']);
    await sleep(300);
    check(applyCount() === uncertainApplies && rowTitles().join('|') === 'registered@example.org|pending@example.org|unknown@example.org', 'uncertain apply was retried or the refresh did not reflect the outcome');

    // Malformed result after mutation.
    await choose('pending@example.org', 'notify');
    setScenario('malformed-result');
    await confirm('pending@example.org', 'notify', ['Do not retry automatically', 'malformed JSON']);
    check(rowTitles().length === 3, 'malformed result changed the retained row count');

    // Misidentified result after mutation.
    await choose('registered@example.org', 'notify');
    setScenario('misidentified-result');
    await confirm('registered@example.org', 'notify', ['mismatched source action result', 'Do not retry automatically']);
    check(subtitleFor('registered@example.org').includes('Mode: notify'), 'misidentified result did not refresh the actual state');

    // Slow apply: native close is disabled, controls are inert, and a duplicate confirm is suppressed.
    await choose('unknown@example.org', 'auto');
    setScenario('slow-apply');
    const slowBefore = applyCount();
    production._sourceConfirm.emit('clicked');
    check(production._busy && window.get_deletable() === false, 'slow source apply left native close enabled');
    check(!production._cancelButton.get_sensitive() && !production._sourceConfirm.get_sensitive() && !dropdownFor('unknown@example.org').get_sensitive(),
        'slow source apply left controls active');
    production._sourceConfirm.emit('clicked');
    await until('slow source apply to settle', refreshDone);
    check(applyCount() === slowBefore + 1, 'duplicate confirm invoked a second source apply');
    check(window.get_deletable() === true, 'slow source apply did not restore native close');
    check(subtitleFor('unknown@example.org').includes('Mode: auto'), 'slow source apply did not refresh the target');

    // Exact fixture contract: argv, stdin/stdout pairing and every call count.
    check(JSON.stringify(callSummary()) === JSON.stringify(EXPECTED_CALLS), `source call sequence mismatch: ${callSummary().join(' | ')}`);
    for (const call of calls().filter(item => item.argv[3] === '--apply-json')) {
        const preview = calls().filter(item => item.argv[3] === '--preview-json' && item.argv[1] === call.argv[1] && item.argv[2] === call.argv[2]).at(-1);
        check(preview && sameJson(call.stdin, preview.stdout), `apply stdin was not the reviewed preview for ${call.argv[1]}`);
    }
    return callSummary().length;
}
