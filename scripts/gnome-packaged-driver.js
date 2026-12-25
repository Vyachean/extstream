// CI-only driver for the packaged companion native phase. It is a separate test
// extension whose preferences entry point imports the canonical installed
// prefs.js by absolute file URI and instantiates the real ProductionPreferences.
// It drives the actual GTK widgets (text entry, buttons, dropdowns) through their
// signals and never calls backend methods or reconstructs reviewed JSON. It pauses
// at named checkpoints so test-gnome-packaged.sh can inspect the real CLI state.
import GLib from 'gi://GLib';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
// Rendered by test-gnome-packaged.sh to the canonical installed prefs.js URI.
import ProductionPreferences from '__CANONICAL_PREFS_URI__';

const DASH_UUID = 'dash-suggestions@vyachean.github.io';
const DASH_INPUT = 'https://github.com/Vyachean/gnome-extension-dash-suggestions';
const DASH_CANONICAL = 'https://github.com/vyachean/gnome-extension-dash-suggestions';
// Observed public stable release, pinned by its exact identities. Repository and owner IDs are read from the preview.
const DASH_TAG = 'v0.1.7';
const DASH_RELEASE_ID = '496617469';
const DASH_ASSET = 'dash-suggestions@vyachean.github.io.shell-extension.zip';
const DASH_ASSET_ID = '936806513';
const DASH_DIGEST = 'sha256:5b34c6991fee6208d38ff2479f7ece25bd8c0f71193de7db8c9be3f5fb97aed2';
// Dropdown indexes from SOURCE_ACTION_CHOICES in companion/prefs.js.
const ACTION_INDEX = {notify: 1, auto: 2, remove: 3};
const HANDOFF = GLib.build_filenamev([GLib.get_user_config_dir(), 'extstream-packaged']);

function handoffPath(name) { return GLib.build_filenamev([HANDOFF, name]); }
function exists(name) { return GLib.file_test(handoffPath(name), GLib.FileTest.EXISTS); }
function write(name, text) { GLib.file_set_contents(handoffPath(name), `${text}\n`); }
function check(condition, message) { if (!condition) throw new Error(message); }
function sleep(ms) {
    return new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
        resolve();
        return GLib.SOURCE_REMOVE;
    }));
}
async function until(description, predicate, timeoutMs = 120_000) {
    const started = GLib.get_monotonic_time();
    while (!predicate()) {
        if (GLib.get_monotonic_time() - started > timeoutMs * 1000)
            throw new Error(`timed out waiting for ${description}`);
        await sleep(100);
    }
}

async function runScenario(production, window) {
    const idle = () => !production._busy;
    const refreshed = () => idle() && production._refreshIdle === 0 && !production._refreshQueued;
    const rowTitles = () => production._rows.map(row => row.get_title());
    const rowIndex = uuid => {
        const index = rowTitles().indexOf(uuid);
        check(index >= 0, `row ${uuid} is missing`);
        return index;
    };
    const subtitle = uuid => production._rows[rowIndex(uuid)].get_subtitle();
    const choose = async (action, expectedAction) => {
        production._dropdowns[rowIndex(DASH_UUID)].set_selected(ACTION_INDEX[action]);
        await until(`${action} review`, () => idle() && production._sourceReview !== null &&
            production._sourceReview.uuid === DASH_UUID && production._sourceReview.action === expectedAction);
    };
    const confirmSource = async (action, expectedText) => {
        check(production._sourceConfirm.get_sensitive(), `${action} confirm is not sensitive`);
        production._sourceConfirm.emit('clicked');
        await until(`${action} result`, () => refreshed() && production._sourceReview === null);
        check(production._sourceReviewStatus.get_label().includes(expectedText),
            `${action} status lacked "${expectedText}": ${production._sourceReviewStatus.get_label()}`);
    };
    const checkpoint = async name => {
        write(`checkpoint-${name}`, name);
        await until(`shell acknowledgement for ${name}`, () => exists(`ack-${name}`), 240_000);
    };

    await until('initial source refresh', () => idle() && production._status.get_label() !== 'Loading tracked sources…');
    check(window.get_visible() && window.get_mapped(), 'preferences window is not mapped');
    check(!rowTitles().includes(DASH_UUID), 'dash-suggestions is already tracked');
    await checkpoint('opened');

    // URL input: a typed URL is previewed only after the explicit Preview click, and any URL change invalidates the review.
    production._url.set_text(DASH_INPUT);
    production._previewButton.emit('clicked');
    await until('first preview', () => idle() && production._review !== null);
    check(production._url.get_text() === DASH_CANONICAL, `URL was not normalized: ${production._url.get_text()}`);
    production._url.set_text(`${DASH_CANONICAL}/`);
    check(production._review === null && !production._applyButton.get_sensitive(), 'URL change kept the review');
    production._url.set_text(DASH_INPUT);
    production._previewButton.emit('clicked');
    await until('second preview', () => idle() && production._review !== null);
    production._cancelReviewButton.emit('clicked');
    check(production._review === null && !production._applyButton.get_sensitive(), 'cancel kept the review');
    check(!rowTitles().includes(DASH_UUID), 'cancelled preview added a source');

    // Preview the exact observed release; no source is added until an explicit mode is confirmed.
    production._previewButton.emit('clicked');
    await until('final preview', () => idle() && production._review !== null);
    const review = production._review;
    check(review.uuid === DASH_UUID && review.release_tag === DASH_TAG && review.release_id === DASH_RELEASE_ID,
        `preview release identity differs: ${review.uuid} ${review.release_tag} ${review.release_id}`);
    check(review.asset_name === DASH_ASSET && review.asset_id === DASH_ASSET_ID && review.digest === DASH_DIGEST,
        `preview asset identity differs: ${review.asset_name} ${review.asset_id} ${review.digest}`);
    check(review.repository_url === DASH_CANONICAL && /^[0-9]+$/.test(review.repository_id) &&
        /^[0-9]+$/.test(review.owner_id), 'preview repository identity is malformed');
    check(review.registered_only === false && review.existing_mode === null, 'preview reports prior state');
    check(!production._applyButton.get_sensitive(), 'apply was enabled before an explicit mode');
    check(production._reviewLabel.get_label().includes(`Release: ${DASH_TAG} (ID ${DASH_RELEASE_ID})`),
        'displayed release identity is missing');
    await checkpoint('previewed');

    // Explicit notify confirmation adds exactly one source through the real CLI.
    production._mode.set_selected(1);
    production._applyButton.emit('clicked');
    await until('notify add', () => idle() && production._review === null && rowTitles().includes(DASH_UUID) && refreshed());
    check(subtitle(DASH_UUID).includes('Mode: notify'), 'added row is not notify mode');
    check(production._reviewStatus.get_label().startsWith(`Added ${DASH_UUID} at ${DASH_TAG} with notify mode.`),
        `add status mismatch: ${production._reviewStatus.get_label()}`);
    await checkpoint('added-notify');

    // Apply automatically: the review shows the current mode and the confirm applies exactly that action.
    await choose('auto', 'auto');
    check(production._sourceReview.current_mode === 'notify', 'auto review did not show current notify mode');
    production._sourceConfirm.emit('clicked');
    await until('auto apply', () => idle() && refreshed() && subtitle(DASH_UUID).includes('Mode: auto'));
    await checkpoint('auto');

    // Stale review: the reviewed notify preview is invalidated by a real CLI change made while the review is open.
    await choose('notify', 'notify');
    check(production._sourceReview.current_mode === 'auto', 'stale review did not show current auto mode');
    await checkpoint('stale-ready');
    check(production._sourceReview !== null, 'stale review was lost before confirmation');
    production._sourceConfirm.emit('clicked');
    await until('stale refusal', () => idle() && refreshed() && production._sourceReview === null);
    check(production._sourceReviewStatus.get_label().includes('Do not retry automatically'),
        `stale refusal not reported: ${production._sourceReviewStatus.get_label()}`);
    check(subtitle(DASH_UUID).includes('Mode: notify'), 'stale refusal did not refresh to the resulting state');
    await checkpoint('stale-refused');

    // Revoke and re-grant automatic permission through real confirmations.
    await choose('auto', 'auto');
    await confirmSource('auto', 'Automatic mode set');
    await until('auto refresh', () => refreshed() && subtitle(DASH_UUID).includes('Mode: auto'));
    await checkpoint('auto-again');
    await choose('notify', 'notify');
    await confirmSource('notify', 'Notify mode set');
    await until('notify refresh', () => refreshed() && subtitle(DASH_UUID).includes('Mode: notify'));
    await checkpoint('notify-revoked');

    // Stop tracking keeps the installed files and settings; the row disappears only after the CLI refresh.
    await choose('remove', 'remove');
    await confirmSource('remove', 'Tracking stopped; installed files kept');
    await until('removed row', () => refreshed() && !rowTitles().includes(DASH_UUID));
    await checkpoint('removed');
}

export default class PackagedDriverPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        const production = new ProductionPreferences(this.metadata);
        production.fillPreferencesWindow(window);
        write('driver-started', 'packaged preferences driver started');
        runScenario(production, window).then(() => {
            write('done', 'packaged-ui-complete');
            window.close();
        }).catch(error => {
            write('failed', `${error?.message ?? error}`);
            window.close();
        });
    }
}
