import { executablePath } from './config.js';
import { isValidRepositoryUrl, sourceTitle } from './client.js';
import { plain } from './preferences-presentation.js';
import { createSourceRow as createOverviewSourceRow, } from './preferences-overview.js';
import { composePreferencesUIRoot } from './preferences-ui-composition.js';
import { connectRootLifecycle, connectRootNavigation } from './preferences-ui-lifecycle.js';
import { PreferencesOperation } from './preferences-operation.js';
import { createSourceListRow, SourceListState } from './preferences-source-list.js';
import { cancelPreferencesRead, createPreferencesUIControlPorts, leavePreferencesSubpage, openInstallReview as openInstallReviewControl, openSourceDetails, popPreferencesSubpage, refreshPreferencesSources, setPreferencesBusy, showInstallLinkRefusal as showInstallLinkRefusalControl, showPreferencesToast, } from './preferences-ui-controls.js';
const PREFERENCES_WIDTH = 620;
const PREFERENCES_HEIGHT = 680;
function currentExecutablePath() {
    if (executablePath === null) {
        throw new Error('Extstream executable path is not configured.');
    }
    return executablePath;
}
export default class ExtstreamPreferencesUI {
    // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 preferences require this concrete window.
    window;
    isCurrentOwner;
    operation = new PreferencesOperation();
    sourceList = new SourceListState();
    overview = null;
    add = null;
    details = null;
    installFlow = null;
    sourceActionFlow = null;
    windowLifecycle = null;
    selectedSource = null;
    activeSubpage = null;
    shownSubpage = null;
    activeToast = null;
    get overviewView() {
        if (this.overview === null) {
            throw new Error('Preferences overview is not initialized.');
        }
        return this.overview;
    }
    set overviewView(view) {
        this.overview = view;
    }
    get addView() {
        if (this.add === null) {
            throw new Error('Preferences add view is not initialized.');
        }
        return this.add;
    }
    set addView(view) {
        this.add = view;
    }
    get sourceDetailsView() {
        if (this.details === null) {
            throw new Error('Preferences source view is not initialized.');
        }
        return this.details;
    }
    set sourceDetailsView(view) {
        this.details = view;
    }
    get installReview() {
        if (this.installFlow === null) {
            throw new Error('Preferences install flow is not initialized.');
        }
        return this.installFlow;
    }
    set installReview(flow) {
        this.installFlow = flow;
    }
    get sourceFlow() {
        if (this.sourceActionFlow === null) {
            throw new Error('Preferences source flow is not initialized.');
        }
        return this.sourceActionFlow;
    }
    set sourceFlow(flow) {
        this.sourceActionFlow = flow;
    }
    get lifecycle() {
        if (this.windowLifecycle === null) {
            throw new Error('Preferences lifecycle is not initialized.');
        }
        return this.windowLifecycle;
    }
    set lifecycle(lifecycle) {
        this.windowLifecycle = lifecycle;
    }
    // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 preferences use Adw.PreferencesWindow.
    constructor(window, isCurrentOwner = () => true) {
        this.window = window;
        this.isCurrentOwner = isCurrentOwner;
        this.initialize();
    }
    initialize() {
        const { window } = this;
        window.set_title('Extstream');
        window.set_default_size(PREFERENCES_WIDTH, PREFERENCES_HEIGHT);
        const composition = composePreferencesUIRoot(this, currentExecutablePath());
        this.overviewView = composition.overviewView;
        this.addView = composition.addView;
        this.sourceDetailsView = composition.sourceDetailsView;
        this.installReview = composition.installReview;
        this.sourceFlow = composition.sourceFlow;
        // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 preferences pages are added through this API.
        window.add(this.overviewView.page);
        connectRootNavigation(this);
        this.lifecycle = connectRootLifecycle(this);
    }
    openInstallReview(repositoryUrl) {
        return openInstallReviewControl(createPreferencesUIControlPorts(this), this.activeSubpage, repositoryUrl, isValidRepositoryUrl, (message) => {
            this.clearReview(message);
        });
    }
    showInstallLinkRefusal(message) {
        showInstallLinkRefusalControl(createPreferencesUIControlPorts(this), this.activeSubpage, message);
    }
    start() {
        this.lifecycle.start();
    }
    get timer() {
        return this.lifecycle.timerId;
    }
    get refreshIdle() {
        return this.lifecycle.refreshIdleId;
    }
    pausePeriodicRefresh() {
        this.lifecycle.pausePeriodicRefresh();
    }
    startPeriodicRefresh() {
        this.lifecycle.startPeriodicRefresh();
    }
    handleCloseRequest() {
        return this.lifecycle.handleCloseRequest();
    }
    showToast(title) {
        showPreferencesToast(this.window, () => this.activeToast, (toast) => {
            this.activeToast = toast;
        }, title);
    }
    handleApplyError(error) {
        this.addView.reviewStatus.set_label(`Could not confirm installation. Do not retry automatically. ${plain(error)} Inspect with extstream list and extstream doctor.`);
        this.operation.requestRefresh();
    }
    get review() {
        return this.installReview.reviewed;
    }
    get sourceReview() {
        return this.sourceFlow.reviewed;
    }
    syncApplySensitive() {
        this.installReview.syncApplySensitive();
    }
    clearReview(message) {
        this.installReview.clear(message);
    }
    get busy() {
        return this.operation.busy;
    }
    get applying() {
        return this.operation.applying;
    }
    get closed() {
        return this.operation.isClosed;
    }
    get operationKind() {
        return this.operation.kind;
    }
    get cancellable() {
        return this.operation.cancellable;
    }
    get refreshQueued() {
        return this.operation.hasQueuedRefresh;
    }
    get popAfterApply() {
        return this.operation.hasQueuedPop;
    }
    setBusy(busy) {
        setPreferencesBusy(createPreferencesUIControlPorts(this), busy);
    }
    cancelRead(message) {
        cancelPreferencesRead(createPreferencesUIControlPorts(this), message);
    }
    exclusive(kind, action) {
        return this.lifecycle.exclusive(kind, action);
    }
    get rows() {
        return this.sourceList.rows;
    }
    get rowSources() {
        return this.sourceList.sources;
    }
    get snapshots() {
        return this.sourceList.sourceSnapshots;
    }
    get sourceRowsByUuid() {
        return this.sourceList.sourceLookup;
    }
    sourceResultTitle(uuid) {
        const row = this.selectedSource?.uuid === uuid
            ? this.selectedSource
            : this.sourceRowsByUuid.get(uuid);
        if (row !== undefined) {
            return sourceTitle(row);
        }
        const [local] = uuid.split('@', 1);
        return local === undefined || local.length === 0 ? uuid : local;
    }
    createSourceRow(row) {
        return createSourceListRow(createOverviewSourceRow, row, (source) => {
            this.openSource(this.sourceRowsByUuid.get(source.uuid) ?? source);
        });
    }
    openSource(row) {
        openSourceDetails(createPreferencesUIControlPorts(this), this.activeSubpage, row);
    }
    popSubpage() {
        return popPreferencesSubpage(this.window, this.applying);
    }
    leaveSubpage(page) {
        leavePreferencesSubpage(createPreferencesUIControlPorts(this), page, this.review, this.sourceReview, (message) => {
            this.clearReview(message);
        });
    }
    async refresh() {
        await this.exclusive('refresh', async (cancellable) => {
            await refreshPreferencesSources(createPreferencesUIControlPorts(this), currentExecutablePath(), cancellable, this.isCurrentOwner, (row) => this.createSourceRow(row));
        });
    }
    previewInstall() {
        return this.installReview.preview();
    }
    applyInstall() {
        return this.installReview.apply();
    }
}
