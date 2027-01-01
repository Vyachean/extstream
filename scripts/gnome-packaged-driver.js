// CI-only driver for the packaged companion native phase. It is a separate test
// extension whose preferences entry point imports the canonical installed
// prefs.js by absolute file URI and instantiates the real ProductionPreferences
// with the canonical installed metadata. It drives the actual GTK widgets (text
// entry, buttons, dropdowns) through their signals and never calls backend methods
// or reconstructs reviewed JSON. It pauses at named checkpoints so
// test-gnome-packaged.sh can inspect the real CLI state.
//
// Credential: the CI token is read from its 0600 file and placed only in this
// preferences process's environment, which the CLI children it spawns inherit. It
// is removed when the scenario ends, and it is never written to the handoff, the
// D-Bus or Shell environment, argv or a trace.
import Gio from 'gi://Gio';
import Adw from 'gi://Adw';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import Pango from 'gi://Pango';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
// Rendered by test-gnome-packaged.sh to the canonical installed prefs.js URI and
// to JSON string literals for the canonical directory and the token file path.
import ProductionPreferences from '__CANONICAL_PREFS_URI__';

const CANONICAL_DIR = __CANONICAL_DIR__;
const CI_TOKEN_PATH = __CI_TOKEN_PATH__;
const DRIVER_UUID = 'extstream-packaged-driver@example.org';
const CANONICAL_UUID = 'extstream@vyachean.github.io';
const DASH_UUID = 'dash-suggestions@vyachean.github.io';
const DASH_INPUT = 'https://github.com/Vyachean/gnome-extension-dash-suggestions';
// Synthetic D1b sources seeded by the compiled host fixture; never enabled and never added through the UI.
const RESTRICTION_PENDING_UUID = 'extstream-restriction-pending@example.org';
const RESTRICTION_PREVIOUS_UUID = 'extstream-restriction-previous@example.org';
const TOKEN_ENV = 'EXTSTREAM_GITHUB_TOKEN';
const EXPECTED_KEYS = [
    'uuid', 'repository_url', 'repository_id', 'owner_id', 'release_tag', 'release_id',
    'asset_name', 'asset_id', 'digest', 'canonical_version_name', 'canonical_version',
];
const HANDOFF = GLib.build_filenamev([GLib.get_user_config_dir(), 'extstream-packaged']);
let traceLength = 0;
const TRACE_LIMIT = 32 * 1024;
const PROCESS_ID = new Gio.Credentials().get_unix_pid();
const diagnosticTimers = [];

function trace(event) {
    if (!/^[a-z][a-z0-9-]{0,47}$/.test(event) || traceLength >= TRACE_LIMIT) return;
    const line = JSON.stringify({monotonic_us: GLib.get_monotonic_time(), event, pid: PROCESS_ID}) + '\n';
    try {
        const path = handoffPath('driver-trace.jsonl');
        const previous = exists('driver-trace.jsonl') ? readText(path) : '';
        if (previous.length + line.length > TRACE_LIMIT) return;
        GLib.file_set_contents(path, previous + line);
        traceLength = previous.length + line.length;
    } catch (_) {
        // Diagnostics must never alter the production UI journey.
    }
}

function handoffPath(name) { return GLib.build_filenamev([HANDOFF, name]); }
function exists(name) { return GLib.file_test(handoffPath(name), GLib.FileTest.EXISTS); }
function write(name, text) { GLib.file_set_contents(handoffPath(name), `${text}\n`); }
function writeAtomic(name, text) {
    const target = handoffPath(name);
    const temporary = `${target}.tmp`;
    GLib.file_set_contents(temporary, text);
    Gio.File.new_for_path(temporary).move(Gio.File.new_for_path(target), Gio.FileCopyFlags.OVERWRITE, null, null);
}
function check(condition, message) { if (!condition) throw new Error(message); }
function readText(path) {
    const [ok, bytes] = GLib.file_get_contents(path);
    check(ok, `unreadable file: ${path}`);
    return new TextDecoder().decode(bytes);
}
function windowIsActive(window) {
    const active = window.is_active;
    check(typeof active === 'boolean', 'GTK window is_active property is not boolean');
    return active;
}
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

// Read the token only after the file's mode is confirmed; the value is never logged.
function readCredential() {
    const info = Gio.File.new_for_path(CI_TOKEN_PATH).query_info('unix::mode', Gio.FileQueryInfoFlags.NONE, null);
    check((info.get_attribute_uint32('unix::mode') & 0o777) === 0o600, 'CI token file is not mode 0600');
    const token = readText(CI_TOKEN_PATH).trim();
    check(token.length > 0 && !/\s/.test(token), 'CI token file is empty or malformed');
    return token;
}

// The shell resolved these from the latest stable GitHub release before the UI started.
function readExpected() {
    const expected = JSON.parse(readText(handoffPath('expected.json')));
    for (const key of EXPECTED_KEYS)
        check(expected[key] !== undefined && expected[key] !== null && `${expected[key]}`.length > 0,
            `expected identity lacks ${key}`);
    check(expected.uuid === DASH_UUID, 'expected identity is for another UUID');
    return expected;
}

// The canonical installed metadata, with the path and the dir Gio.File GNOME provides for installed extensions.
// ExtensionPreferences reads metadata.dir as a Gio.File, so a path string alone is not enough.
function readCanonicalMetadata(expected) {
    const metadata = JSON.parse(readText(GLib.build_filenamev([CANONICAL_DIR, 'metadata.json'])));
    check(metadata.uuid === CANONICAL_UUID, 'canonical metadata uuid differs');
    check(metadata['version-name'] === expected.canonical_version_name && metadata.version === expected.canonical_version,
        'canonical metadata version differs from the installed package');
    return {...metadata, path: CANONICAL_DIR, dir: Gio.File.new_for_path(CANONICAL_DIR)};
}

async function runScenario(production, window, expected) {
    let visualStateName = null;
    const writeVisualState = () => {
        if (visualStateName === null) return;
        const allocation = widget => {
            const rect = widget.get_allocation();
            return {visible: widget.get_visible(), mapped: widget.get_mapped(), width: rect.width, height: rect.height};
        };
        const toolbar = production._activeSubpage === production._addView.navigationPage ? production._addView.toolbarView :
            production._activeSubpage === production._sourceDetailsView.navigationPage ? production._sourceDetailsView.toolbarView : null;
        const header = production._activeSubpage === production._addView.navigationPage ? production._addView.headerBar :
            production._activeSubpage === production._sourceDetailsView.navigationPage ? production._sourceDetailsView.headerBar : null;
        write(`visual-state-${visualStateName}.json`, JSON.stringify({
            title: window.get_title(),
            width: window.get_width(),
            height: window.get_height(),
            mapped: window.get_mapped(),
            visible: window.get_visible(),
            active: windowIsActive(window),
            page: production._activeSubpage === production._addView.navigationPage ? 'add' :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? 'detail' : 'overview',
            selected_uuid: production._selectedSource?.uuid ?? null,
            rows: rowTitles().length,
            row_uuids: rowTitles(),
            row_states: production._rowSources.map(row => ({uuid: row.uuid, state: row.state})),
            root_page: allocation(production._overviewView.page),
            root_group: allocation(production._overviewView.group),
            empty_message: production._overviewView.emptyGuidance.get_visible() ? production._overviewView.emptyGuidance.get_label() : '',
            operation_feedback: production._overviewView.status.get_visible() ? production._overviewView.status.get_label() : '',
            row_widgets: production._rows.map((row, index) => ({...allocation(row), uuid: production._rowSources[index].uuid,
                title: row.get_title(), subtitle: row.get_subtitle()})),
            native_toolbar: toolbar === null ? null : allocation(toolbar),
            native_header_bar: header === null ? null : allocation(header),
            native_back_button: header === null ? null : header.get_show_back_button(),
            native_title_visible: header === null ? null : header.get_show_title(),
            navigation_page_title: production._activeSubpage?.get_title() ?? null,
            page_content: production._activeSubpage === production._addView.navigationPage ? allocation(production._addView.page) :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? allocation(production._sourceDetailsView.detailPage) : null,
            visible_summary: production._activeSubpage === production._addView.navigationPage ? production._addView.reviewLabel.get_label() :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? production._sourceDetailsView.sourceReviewLabel.get_label() : '',
            technical_details: production._activeSubpage === production._addView.navigationPage ? {
                visible: production._addView.reviewTechnical.get_visible(), expanded: production._addView.reviewTechnical.get_expanded()} :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? {
                    visible: production._sourceDetailsView.sourceTechnical.get_visible(), expanded: production._sourceDetailsView.sourceTechnical.get_expanded()} : null,
            review_buttons: production._activeSubpage === production._addView.navigationPage ? {
                primary_visible: production._addView.applyButton.get_visible(), primary_sensitive: production._addView.applyButton.get_sensitive(),
                cancel_visible: production._addView.cancelReviewButton.get_visible()} : production._activeSubpage === production._sourceDetailsView.navigationPage ? {
                    primary_visible: production._sourceDetailsView.sourceConfirm.get_visible(), primary_sensitive: production._sourceDetailsView.sourceConfirm.get_sensitive(),
                    cancel_visible: production._sourceDetailsView.sourceCancel.get_visible()} : null,
            detail_actions: production._activeSubpage === production._sourceDetailsView.navigationPage ? {
                notify: allocation(production._sourceDetailsView.detailNotifyRow), automatic: allocation(production._sourceDetailsView.detailAutoRow),
                remove: allocation(production._sourceDetailsView.detailRemoveRow)} : null,
            technical_expanded: production._activeSubpage === production._addView.navigationPage ?
                production._addView.reviewTechnical.get_expanded() : production._sourceDetailsView.sourceTechnical.get_expanded(),
            root_controls: [production._overviewView.addButton, production._overviewView.retry].map(widget => ({
                label: widget.get_label?.() ?? '', ...allocation(widget)})),
            input_method: 'GTK widget signals; GNOME NavigationPage root/detail and Back transitions verified by the native preferences harness',
            dark: Adw.StyleManager.get_default().get_dark(),
            color_scheme: Adw.StyleManager.get_default().get_dark() ? 'prefer-dark' : 'prefer-light',
            probe: 'installed canonical prefs.js in the native GTK driver window',
        }));
    };
    let lastOperation = '';
    diagnosticTimers.push(GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
        const operation = production._busy ? (production._operationKind ?? 'busy') : 'idle';
        if (operation !== lastOperation) {
            trace(operation === 'idle' ? `operation-${lastOperation}-return` : `operation-${operation}-start`);
            lastOperation = operation;
        }
        return GLib.SOURCE_CONTINUE;
    }));
    diagnosticTimers.push(GLib.timeout_add(GLib.PRIORITY_DEFAULT, 5_000, () => {
        write('driver-heartbeat', `${GLib.get_real_time()}`);
        return GLib.SOURCE_CONTINUE;
    }));
    const idle = () => !production._busy;
    const refreshed = () => idle() && production._refreshIdle === 0 && !production._refreshQueued;
    const pausePeriodicRefresh = async () => {
        await until('periodic refresh to settle before stale handoff', refreshed);
        check(production._timer !== 0, 'periodic refresh timer was already stopped');
        production._pausePeriodicRefresh();
        trace('stale-periodic-refresh-paused');
    };
    const resumePeriodicRefresh = () => {
        check(production._timer === 0, 'periodic refresh timer was not paused');
        production._startPeriodicRefresh();
        check(production._timer !== 0, 'periodic refresh timer was not resumed');
        trace('stale-periodic-refresh-resumed');
    };
    const rowTitles = () => production._rowSources.map(row => row.uuid);
    const rowIndex = uuid => {
        const index = rowTitles().indexOf(uuid);
        check(index >= 0, `row ${uuid} is missing`);
        return index;
    };
    const subtitle = uuid => production._rows[rowIndex(uuid)].get_subtitle();
    const resizeWindow = async width => {
        window.set_default_size(width, 680);
        await until(`window width ${width}`, () => Math.abs(window.get_width() - width) <= 8, 5_000);
    };
    const assertMutationGuards = () => {
        trace('mutation-guards-before');
        check(!production._window.get_deletable(), 'window close was not guarded during a mutation');
        check(!production._addView.navigationPage.get_can_pop() && !production._sourceDetailsView.navigationPage.get_can_pop(),
            'keyboard or gesture navigation was not guarded during a mutation');
        check(!production._popSubpage(), 'programmatic pop escaped the mutation guard');
        const testWindow = new Gtk.Window();
        testWindow.connect('close-request', () => production._handleCloseRequest());
        check(testWindow.emit('close-request') === true,
            'standalone GTK close request handler did not block close during a mutation');
        testWindow.destroy();
        trace('mutation-guards-after');
    };
    const openSource = async uuid => {
        if (production._activeSubpage !== null) {
            check(production._popSubpage(), 'native Back transition refused outside a mutation');
            await until('native Back to overview', () => production._activeSubpage === null && production._shownSubpage === null);
        }
        if (production._selectedSource?.uuid !== uuid)
            production._rows[rowIndex(uuid)].emit('activated');
        await until(`detail page for ${uuid}`, () => production._activeSubpage === production._sourceDetailsView.navigationPage &&
            production._shownSubpage === production._sourceDetailsView.navigationPage &&
            production._selectedSource?.uuid === uuid);
    };
    const openAdd = async () => {
        production._overviewView.addButton.emit('clicked');
        await until('add page fully shown', () => production._activeSubpage === production._addView.navigationPage &&
            production._shownSubpage === production._addView.navigationPage);
    };
    const detailActionButton = action => {
        switch (action) {
            case 'notify': return production._sourceDetailsView.detailNotify;
            case 'auto': return production._sourceDetailsView.detailAuto;
            case 'remove': return production._sourceDetailsView.detailRemove;
            default: throw new Error(`unknown detail action: ${action}`);
        }
    };
    const choose = async (action, expectedAction) => {
        await openSource(DASH_UUID);
        detailActionButton(action).emit('clicked');
        await until(`${action} review`, () => idle() && production._sourceReview !== null &&
            production._sourceReview.uuid === DASH_UUID && production._sourceReview.action === expectedAction);
        production._sourceDetailsView.sourceTechnical.set_expanded(true);
    };
    const confirmSource = async (action, expectedText) => {
        check(production._sourceDetailsView.sourceConfirm.get_sensitive(), `${action} confirm is not sensitive`);
        production._sourceDetailsView.sourceConfirm.emit('clicked');
        assertMutationGuards();
        await until(`${action} result`, () => refreshed() && production._sourceReview === null);
        check(production._sourceDetailsView.sourceReviewStatus.get_label().includes(expectedText),
            `${action} status lacked "${expectedText}": ${production._sourceDetailsView.sourceReviewStatus.get_label()}`);
    };
    const chooseFor = async (uuid, action) => {
        await openSource(uuid);
        detailActionButton(action).emit('clicked');
        await until(`${action} review for ${uuid}`, () => idle() && production._sourceReview !== null &&
            production._sourceReview.uuid === uuid && production._sourceReview.action === action);
    };
    // A denied action: the review shows exactly the backend restriction, confirm stays disabled, an
    // attempted confirm changes nothing, and cancellation clears the review without a mutation.
    const deniedReview = async (uuid, action, restriction, name, flags) => {
        await chooseFor(uuid, action);
        const reviewed = production._sourceReview;
        check(JSON.stringify(reviewed.restrictions) === JSON.stringify([restriction]),
            `${action} restrictions differ: ${JSON.stringify(reviewed.restrictions)}`);
        check(reviewed.pending === flags.pending && reviewed.has_previous === flags.hasPrevious,
            `${action} flags differ: pending=${reviewed.pending} has_previous=${reviewed.has_previous}`);
        const lines = production._sourceDetailsView.sourceTechnicalText.get_label().split('\n');
        check(production._sourceDetailsView.sourceReviewLabel.get_label().length < 180,
            `${action} action summary is not concise`);
        production._sourceDetailsView.sourceTechnical.set_expanded(true);
        check(lines.includes(`Restrictions: - ${restriction}`),
            `${action} review lacks the restriction line`);
        check(lines.includes(`Pending delivery: ${flags.pending ? 'yes' : 'no'}`) &&
            lines.includes(`Previous tree recorded: ${flags.hasPrevious ? 'yes' : 'no'}`),
            `${action} review displays the wrong pending or previous flags`);
        check(!production._sourceDetailsView.sourceConfirm.get_sensitive(), `${action} confirm is sensitive while restricted`);
        const humanReason = restriction === 'pending delivery blocks automatic mode' || restriction === 'pending delivery blocks source removal'
            ? 'Pending delivery must finish before this change can be made.'
            : restriction === 'recorded previous tree blocks source removal'
                ? 'A recorded previous extension tree must be resolved before tracking can stop.'
                : 'A verified installed baseline is required before automatic delivery can be enabled.';
        check(production._sourceDetailsView.sourceReviewStatus.get_label() === humanReason,
            `${action} status differs: ${production._sourceDetailsView.sourceReviewStatus.get_label()}`);
        production._sourceDetailsView.sourceConfirm.emit('clicked');
        check(production._sourceReview === reviewed, `${action} attempted confirm changed the review`);
        check(production._sourceDetailsView.sourceReviewStatus.get_label() === humanReason,
            `${action} attempted confirm status differs: ${production._sourceDetailsView.sourceReviewStatus.get_label()}`);
        production._sourceDetailsView.sourceTechnical.set_expanded(false);
        await checkpoint(name);
        check(production._sourceDetailsView.sourceCancel.get_sensitive(), `${action} cancel is unavailable for a restricted review`);
        production._sourceDetailsView.sourceCancel.emit('clicked');
        await until(`${action} cancellation`, () => idle() && production._sourceReview === null);
        check(production._sourceDetailsView.sourceReviewStatus.get_label() === 'Source review cancelled. No source action was applied.',
            `${action} cancellation status differs: ${production._sourceDetailsView.sourceReviewStatus.get_label()}`);
    };
    const captureRequested = async name => {
        trace('capture-start');
        await until('live feedback toast to finish before screenshot', () => production._activeToast === null, 12_000);
        const request = JSON.parse(readText(handoffPath('capture-request.json')));
        const captureName = request.name;
        check(typeof captureName === 'string' && /^[a-z][a-z0-9-]{0,40}$/.test(captureName) &&
            ['prefer-light', 'prefer-dark'].includes(request.theme), `invalid GTK capture request for ${name}`);
        const style = Adw.StyleManager.get_default();
        const originalScheme = style.get_color_scheme();
        style.set_color_scheme(request.theme === 'prefer-dark' ? Adw.ColorScheme.FORCE_DARK : Adw.ColorScheme.FORCE_LIGHT);
        trace('capture-theme-applied');
        await until(`applied GTK theme for ${name}`, () => style.get_dark() === (request.theme === 'prefer-dark'));
        await sleep(100); // let GTK allocate and render the applied style before snapshotting
        await sleep(300); // allow the mapped page and final transition frame to settle
        check(window.get_mapped() && window.get_visible() && window.get_width() > 0 && window.get_height() > 0,
            `window became unmapped before GTK capture ${name}`);
        const snapshot = new Gtk.Snapshot();
        Gtk.WidgetPaintable.new(window).snapshot(snapshot, window.get_width(), window.get_height());
        const node = snapshot.to_node();
        check(node !== null, `GTK snapshot produced no render node for ${name}`);
        const texture = window.get_native().get_renderer().render_texture(node, null);
        check(texture !== null, `GTK renderer produced no texture for ${name}`);
        const pngPath = handoffPath(`capture-${captureName}.png`);
        const temporaryPng = `${pngPath}.tmp`;
        check(texture.save_to_png(temporaryPng), `could not save GTK-rendered capture ${captureName}`);
        Gio.File.new_for_path(temporaryPng).move(Gio.File.new_for_path(pngPath), Gio.FileCopyFlags.OVERWRITE, null, null);
        const captureState = {
            title: window.get_title(), width: window.get_width(), height: window.get_height(),
            mapped: window.get_mapped(), visible: window.get_visible(), active: windowIsActive(window),
            page: production._activeSubpage === production._addView.navigationPage ? 'add' :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? 'detail' : 'overview',
            selected_uuid: production._selectedSource?.uuid ?? null,
            rows: rowTitles().length, row_uuids: rowTitles(),
            row_states: production._rowSources.map(row => ({uuid: row.uuid, state: row.state})),
            root_page: {mapped: production._overviewView.page.get_mapped(), visible: production._overviewView.page.get_visible(),
                width: production._overviewView.page.get_width(), height: production._overviewView.page.get_height()},
            root_group: {mapped: production._overviewView.group.get_mapped(), visible: production._overviewView.group.get_visible(),
                width: production._overviewView.group.get_width(), height: production._overviewView.group.get_height()},
            empty_message: production._overviewView.emptyGuidance.get_visible() ? production._overviewView.emptyGuidance.get_label() : '',
            operation_feedback: production._overviewView.status.get_visible() ? production._overviewView.status.get_label() : '',
            row_widgets: production._rows.map((row, index) => ({mapped: row.get_mapped(), visible: row.get_visible(),
                width: row.get_width(), height: row.get_height(), uuid: production._rowSources[index].uuid,
                title: row.get_title(), subtitle: row.get_subtitle()})),
            native_toolbar: production._activeSubpage === production._addView.navigationPage ? {
                mapped: production._addView.toolbarView.get_mapped(), visible: production._addView.toolbarView.get_visible(),
                width: production._addView.toolbarView.get_width(), height: production._addView.toolbarView.get_height()} :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? {mapped: production._sourceDetailsView.toolbarView.get_mapped(),
                    visible: production._sourceDetailsView.toolbarView.get_visible(), width: production._sourceDetailsView.toolbarView.get_width(),
                    height: production._sourceDetailsView.toolbarView.get_height()} : null,
            native_header_bar: production._activeSubpage === production._addView.navigationPage ? {
                mapped: production._addView.headerBar.get_mapped(), visible: production._addView.headerBar.get_visible(),
                width: production._addView.headerBar.get_width(), height: production._addView.headerBar.get_height()} :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? {mapped: production._sourceDetailsView.headerBar.get_mapped(),
                    visible: production._sourceDetailsView.headerBar.get_visible(), width: production._sourceDetailsView.headerBar.get_width(),
                    height: production._sourceDetailsView.headerBar.get_height()} : null,
            native_back_button: production._activeSubpage === production._addView.navigationPage ?
                production._addView.headerBar.get_show_back_button() : production._activeSubpage === production._sourceDetailsView.navigationPage ?
                    production._sourceDetailsView.headerBar.get_show_back_button() : null,
            native_title_visible: production._activeSubpage === production._addView.navigationPage ?
                production._addView.headerBar.get_show_title() : production._activeSubpage === production._sourceDetailsView.navigationPage ?
                    production._sourceDetailsView.headerBar.get_show_title() : null,
            navigation_page_title: production._activeSubpage?.get_title() ?? null,
            page_content: production._activeSubpage === production._addView.navigationPage ? {
                mapped: production._addView.page.get_mapped(), visible: production._addView.page.get_visible(),
                width: production._addView.page.get_width(), height: production._addView.page.get_height()} :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? {mapped: production._sourceDetailsView.detailPage.get_mapped(),
                    visible: production._sourceDetailsView.detailPage.get_visible(), width: production._sourceDetailsView.detailPage.get_width(),
                    height: production._sourceDetailsView.detailPage.get_height()} : null,
            visible_summary: production._activeSubpage === production._addView.navigationPage ? production._addView.reviewLabel.get_label() :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? production._sourceDetailsView.sourceReviewLabel.get_label() : '',
            technical_details: production._activeSubpage === production._addView.navigationPage ? {
                visible: production._addView.reviewTechnical.get_visible(), expanded: production._addView.reviewTechnical.get_expanded()} :
                production._activeSubpage === production._sourceDetailsView.navigationPage ? {
                    visible: production._sourceDetailsView.sourceTechnical.get_visible(), expanded: production._sourceDetailsView.sourceTechnical.get_expanded()} : null,
            review_buttons: production._activeSubpage === production._addView.navigationPage ? {
                primary_visible: production._addView.applyButton.get_visible(), primary_sensitive: production._addView.applyButton.get_sensitive(),
                cancel_visible: production._addView.cancelReviewButton.get_visible()} : production._activeSubpage === production._sourceDetailsView.navigationPage ? {
                    primary_visible: production._sourceDetailsView.sourceConfirm.get_visible(), primary_sensitive: production._sourceDetailsView.sourceConfirm.get_sensitive(),
                    cancel_visible: production._sourceDetailsView.sourceCancel.get_visible()} : null,
            detail_actions: production._activeSubpage === production._sourceDetailsView.navigationPage ? {
                notify: {mapped: production._sourceDetailsView.detailNotifyRow.get_mapped(), visible: production._sourceDetailsView.detailNotifyRow.get_visible(),
                    width: production._sourceDetailsView.detailNotifyRow.get_width(), height: production._sourceDetailsView.detailNotifyRow.get_height()},
                automatic: {mapped: production._sourceDetailsView.detailAutoRow.get_mapped(), visible: production._sourceDetailsView.detailAutoRow.get_visible(),
                    width: production._sourceDetailsView.detailAutoRow.get_width(), height: production._sourceDetailsView.detailAutoRow.get_height()},
                remove: {mapped: production._sourceDetailsView.detailRemoveRow.get_mapped(), visible: production._sourceDetailsView.detailRemoveRow.get_visible(),
                    width: production._sourceDetailsView.detailRemoveRow.get_width(), height: production._sourceDetailsView.detailRemoveRow.get_height()}} : null,
            technical_expanded: production._activeSubpage === production._addView.navigationPage ?
                production._addView.reviewTechnical.get_expanded() : production._sourceDetailsView.sourceTechnical.get_expanded(),
            active_toast: production._activeToast !== null,
            root_controls: [production._overviewView.addButton, production._overviewView.retry].map(widget => ({label: widget.get_label?.() ?? '',
                mapped: widget.get_mapped(), visible: widget.get_visible(), width: widget.get_width(), height: widget.get_height()})),
            input_method: 'GTK widget signals; GNOME NavigationPage root/detail and Back transitions verified by the native preferences harness',
            dark: style.get_dark(), color_scheme: request.theme,
            probe: 'GTK-rendered mapped window via Gtk.WidgetPaintable in the installed canonical prefs.js driver',
        };
        writeAtomic(`capture-${captureName}.json`, JSON.stringify(captureState));
        style.set_color_scheme(originalScheme);
        trace('capture-theme-restored');
        GLib.unlink(handoffPath('capture-request.json'));
        write(`capture-done-${captureName}`, captureName);
        trace('capture-return');
    };
    const checkpoint = async name => {
        await until(`mapped allocated window for ${name}`, () =>
            window.get_mapped() && window.get_visible() && window.get_width() > 0 && window.get_height() > 0);
        await until(`navigation transition settled for ${name}`, () =>
            production._activeSubpage === production._shownSubpage);
        await sleep(350);
        visualStateName = name;
        writeVisualState();
        trace(`checkpoint-${name}-before`);
        write(`checkpoint-${name}`, name);
        const deadline = GLib.get_monotonic_time() + 240_000_000;
        while (!exists(`ack-${name}`)) {
            if (exists('capture-request.json'))
                await captureRequested(name);
            else {
                check(GLib.get_monotonic_time() < deadline, `timed out waiting for shell checkpoint ${name}`);
                await sleep(100);
            }
        }
        trace(`checkpoint-${name}-ack`);
    };

    // A mapped, visible window whose initial refresh completed successfully. An empty GetExtensionInfo
    // or an unmapped window is not evidence of the preferences UI.
    await until('mapped allocated preferences window', () =>
        window.get_mapped() && window.get_visible() && window.get_width() > 0 && window.get_height() > 0);
    await until('initial source refresh', () => idle() && production._overviewView.status.get_label() !== 'Loading tracked sources…');
    const initialStatus = production._overviewView.status.get_label();
    check(!initialStatus.startsWith('Could not refresh') &&
        (/^\d+ tracked extensions?$/.test(initialStatus) ||
            (initialStatus === '' && production._overviewView.emptyGuidance.get_visible())),
        `initial source refresh failed: ${initialStatus}`);
    check(!rowTitles().includes(DASH_UUID), 'dash-suggestions is already tracked');
    check(production._activeSubpage === null && production._shownSubpage === null,
        'the root preferences page was mistaken for a pushed subpage');
    await checkpoint('opened');

    // URL input: a typed URL is previewed only after the explicit Preview click, and any URL change invalidates the review.
    await openAdd();
    production._addView.url.set_text(DASH_INPUT);
    production._addView.previewButton.emit('clicked');
    await until('first preview', () => idle() && production._review !== null);
    check(production._addView.url.get_text() === expected.repository_url, `URL was not normalized: ${production._addView.url.get_text()}`);
    production._addView.url.set_text('not a GitHub repository URL');
    check(production._review === null && !production._addView.applyButton.get_sensitive(), 'URL change kept the review');
    check(!production._addView.previewButton.get_sensitive(), 'review stayed enabled for a syntactically invalid URL');
    check(production._addView.urlMessage.get_visible(), 'invalid repository URL has no local explanation');
    await checkpoint('url-invalid');
    production._addView.url.set_text(DASH_INPUT);
    production._addView.previewButton.emit('clicked');
    await until('second preview', () => idle() && production._review !== null);
    production._addView.cancelReviewButton.emit('clicked');
    check(production._review === null && !production._addView.applyButton.get_sensitive(), 'cancel kept the review');
    check(!rowTitles().includes(DASH_UUID), 'cancelled preview added a source');
    production._addView.previewButton.emit('clicked');
    await until('back-cancelled preview', () => idle() && production._review !== null);
    check(production._popSubpage(), 'ordinary back pop was refused outside a mutation');
    await until('back from add review', () => production._activeSubpage === null && production._shownSubpage === null);
    check(production._review === null && !production._addView.applyButton.get_sensitive(), 'cancel kept the review');
    check(!rowTitles().includes(DASH_UUID), 'cancelled preview added a source');
    check(production._activeSubpage === null && production._shownSubpage === null,
        'overview was not restored before reopening add page');
    await openAdd();
    production._addView.url.set_text(DASH_INPUT);

    // Preview the resolved release; every displayed identity must equal the expectation line by line.
    production._addView.previewButton.emit('clicked');
    await until('final preview', () => idle() && production._review !== null);
    const review = production._review;
    const same = (actual, wanted, name) =>
        check(`${actual}` === `${wanted}`, `preview ${name} differs: ${actual} != ${wanted}`);
    check(review.uuid === DASH_UUID, `preview UUID differs: ${review.uuid}`);
    same(review.repository_url, expected.repository_url, 'repository URL');
    same(review.repository_id, expected.repository_id, 'repository ID');
    same(review.owner_id, expected.owner_id, 'owner ID');
    same(review.release_tag, expected.release_tag, 'release tag');
    same(review.release_id, expected.release_id, 'release ID');
    same(review.asset_name, expected.asset_name, 'asset name');
    same(review.asset_id, expected.asset_id, 'asset ID');
    same(review.digest, expected.digest, 'digest');
    check(review.registered_only === false && review.existing_mode === null, 'preview reports prior state');
    check(!production._addView.applyButton.get_sensitive(), 'apply was enabled before an explicit mode');
        check(production._addView.notifyRow.get_visible() && production._addView.autoRow.get_visible(),
            'add modes are not shown after a valid preview');
    const displayed = production._addView.reviewTechnicalText.get_label().split('\n');
    for (const line of [
        `Repository URL: ${expected.repository_url}`,
        `Repository ID: ${expected.repository_id}`,
        `UUID: ${DASH_UUID}`,
        `Owner ID: ${expected.owner_id}`,
        `Release ID: ${expected.release_id}`,
        `Asset: ${expected.asset_name}`,
        `Asset ID: ${expected.asset_id}`,
        `Published digest: ${expected.digest}`,
    ])
        check(displayed.includes(line), `displayed review lacks "${line}"`);
    check(production._addView.reviewTechnicalText.get_wrap_mode() === Pango.WrapMode.WORD_CHAR,
        'long release identity text does not wrap at word or character boundaries');
    production._addView.reviewTechnical.set_expanded(false);
    await checkpoint('previewed');

    // Explicit notify confirmation adds exactly one source through the real CLI.
    trace('notify-choice-before');
    production._addView.notifyChoice.set_active(true);
    trace('notify-choice-after');
    trace('notify-click-before');
    production._addView.applyButton.emit('clicked');
    trace('notify-click-after');
    assertMutationGuards();
    await until('notify add', () => idle() && production._review === null && rowTitles().includes(DASH_UUID) && refreshed());
    trace('notify-row-refreshed');
    check(subtitle(DASH_UUID).includes('Notify me'), 'added row is not notify mode');
    check(production._addView.reviewStatus.get_label().startsWith(`Added ${DASH_UUID} at ${expected.release_tag} with notify mode.`),
        `add status mismatch: ${production._addView.reviewStatus.get_label()}`);
    await checkpoint('added-notify');

    // Apply automatically: the review shows the current mode and the confirm applies exactly that action.
    await choose('auto', 'auto');
    check(production._sourceReview.current_mode === 'notify', 'auto review did not show current notify mode');
    check(production._popSubpage(), 'source review Back was refused outside a mutation');
    await until('back from source review', () => production._activeSubpage === null);
    check(production._sourceReview === null, 'back navigation retained a source action review');
    await openSource(DASH_UUID);
    await until('source detail reopened', () => production._activeSubpage === production._sourceDetailsView.navigationPage);
    await choose('auto', 'auto');
    production._sourceDetailsView.sourceConfirm.emit('clicked');
    assertMutationGuards();
    await until('auto apply', () => idle() && refreshed() && subtitle(DASH_UUID).includes('Automatic updates'));
    await checkpoint('auto');

    // Stale review: the reviewed notify preview is invalidated by a real CLI change made while the review is open.
    await choose('notify', 'notify');
    check(production._sourceReview.current_mode === 'auto', 'stale review did not show current auto mode');
    production._sourceDetailsView.sourceTechnical.set_expanded(false);
    await pausePeriodicRefresh();
    await checkpoint('stale-ready');
    check(production._sourceReview !== null, 'stale review was lost before confirmation');
    production._sourceDetailsView.sourceConfirm.emit('clicked');
    await until('stale refusal', () => idle() && refreshed() && production._sourceReview === null);
    resumePeriodicRefresh();
    check(production._sourceDetailsView.sourceReviewStatus.get_label().includes('Do not retry automatically'),
        `stale refusal not reported: ${production._sourceDetailsView.sourceReviewStatus.get_label()}`);
    check(subtitle(DASH_UUID).includes('Notify me'), 'stale refusal did not refresh to the resulting state');
    await checkpoint('stale-refused');

    // Revoke and re-grant automatic permission through real confirmations.
    await choose('auto', 'auto');
    await confirmSource('auto', 'Automatic mode set');
    await until('auto refresh', () => refreshed() && subtitle(DASH_UUID).includes('Automatic updates'));
    await checkpoint('auto-again');
    await choose('notify', 'notify');
    await confirmSource('notify', 'Notify mode set');
    await until('notify refresh', () => refreshed() && subtitle(DASH_UUID).includes('Notify me'));
    await checkpoint('notify-revoked');

    // Stop tracking keeps the installed files and settings; the row disappears only after the CLI refresh.
    await choose('remove', 'remove');
    await confirmSource('remove', 'Tracking stopped; installed files kept');
    await until('removed row', () => refreshed() && !rowTitles().includes(DASH_UUID));
    await until('overview after remove', () => production._activeSubpage === null);
    await resizeWindow(620);
    await checkpoint('removed');

    // D1b: the Shell seeds two harmless synthetic sources with real pending and previous states at
    // this checkpoint. Denied actions must show the exact backend restriction, keep confirm disabled,
    // and an attempted confirm must be inert. Allowed notify is shown without a denial.
    await checkpoint('restrictions-seeded');
    production._refresh();
    await until('synthetic restriction rows', () => refreshed() &&
        rowTitles().includes(RESTRICTION_PENDING_UUID) && rowTitles().includes(RESTRICTION_PREVIOUS_UUID));
    check(production._activeSubpage === null, 'restriction overview capture is not on the mapped root page');
    check(rowTitles().length >= 4, `restriction overview has only ${rowTitles().length} rows`);
    await resizeWindow(620);
    await checkpoint('restrictions-overview');
    await resizeWindow(420);
    const pendingFlags = {pending: true, hasPrevious: false};
    const previousFlags = {pending: false, hasPrevious: true};
    await deniedReview(RESTRICTION_PENDING_UUID, 'auto', 'pending delivery blocks automatic mode', 'restrictions-pending-auto', pendingFlags);
    await deniedReview(RESTRICTION_PENDING_UUID, 'remove', 'pending delivery blocks source removal', 'restrictions-pending-remove', pendingFlags);
    await openSource(RESTRICTION_PENDING_UUID);
    production._sourceDetailsView.detailNotify.emit('clicked');
    check(production._sourceReview === null && !production._sourceDetailsView.sourceConfirm.get_sensitive() &&
        production._sourceDetailsView.sourceReviewStatus.get_label().includes('Already using Notify me'),
        'same-mode notify was presented as a confirmable no-op');
    await checkpoint('restrictions-pending-notify');
    await deniedReview(RESTRICTION_PREVIOUS_UUID, 'remove', 'recorded previous tree blocks source removal', 'restrictions-previous-remove', previousFlags);
    check(production._popSubpage(), 'native Back from restricted detail was refused');
    await until('overview after restricted review', () => production._activeSubpage === null);
}

// The driver fails closed: any error is written as a fixed handoff message, and the
// credential is removed from this process before the window closes.
async function drive(window, production, expected) {
    try {
        write('driver-pid', `${PROCESS_ID}`);
        trace('driver-start');
        write('driver-started', 'packaged preferences driver started');
        await runScenario(production, window, expected);
        write('done', 'packaged-ui-complete');
    } catch (error) {
        trace('driver-failed');
        write('failed', `${error?.message ?? error}`);
    } finally {
        for (const timer of diagnosticTimers.splice(0))
            if (timer) GLib.Source.remove(timer);
        GLib.unsetenv(TOKEN_ENV);
        window.close();
    }
}

export default class PackagedDriverPreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        let production;
        let expected;
        try {
            check(this.metadata?.uuid === DRIVER_UUID, 'driver metadata uuid differs');
            expected = readExpected();
            // Scoped before the first refresh so every CLI child spawned by this window inherits it.
            check(GLib.setenv(TOKEN_ENV, readCredential(), true), 'could not scope the CI credential to the preferences process');
            const adapter = new ProductionPreferences(readCanonicalMetadata(expected));
            production = adapter._ui;
            production.fillPreferencesWindow(window);
            window.set_default_size(420, 680);
        } catch (error) {
            GLib.unsetenv(TOKEN_ENV);
            write('failed', `${error?.message ?? error}`);
            window.close();
            return;
        }
        drive(window, production, expected);
    }
}
