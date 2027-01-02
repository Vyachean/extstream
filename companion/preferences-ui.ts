import type Adw from 'gi://Adw';
import type Gio from 'gi://Gio';
import type { SourceRow } from './client-views.js';
import { executablePath } from './config.js';
import { isValidRepositoryUrl, sourceTitle } from './client.js';
import { plain } from './preferences-presentation.js';
import type { createAddReviewView } from './preferences-add-view.js';
import {
    createSourceRow as createOverviewSourceRow,
    type createOverviewView,
} from './preferences-overview.js';
import type { createSourceDetailsView } from './preferences-source-view.js';
import { composePreferencesUIRoot } from './preferences-ui-composition.js';
import { connectRootLifecycle, connectRootNavigation } from './preferences-ui-lifecycle.js';
import { PreferencesOperation, type OperationKind } from './preferences-operation.js';
import type { PreferencesWindowLifecycle } from './preferences-window-lifecycle.js';
import type { InstallReviewFlow } from './preferences-install-flow.js';
import type { SourceActionFlow } from './preferences-source-flow.js';
import { createSourceListRow, SourceListState } from './preferences-source-list.js';
import {
    cancelPreferencesRead,
    createPreferencesUIControlPorts,
    leavePreferencesSubpage,
    openInstallReview as openInstallReviewControl,
    openSourceDetails,
    popPreferencesSubpage,
    refreshPreferencesSources,
    setPreferencesBusy,
    showInstallLinkRefusal as showInstallLinkRefusalControl,
    showPreferencesToast,
} from './preferences-ui-controls.js';

const PREFERENCES_WIDTH = 620;
const PREFERENCES_HEIGHT = 680;

function currentExecutablePath(): string {
    if (executablePath === null) {
        throw new Error('Extstream executable path is not configured.');
    }
    return executablePath;
}

export default class ExtstreamPreferencesUI {
    // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 preferences require this concrete window.
    public readonly window: Adw.PreferencesWindow;
    public readonly isCurrentOwner: () => boolean;
    public readonly operation = new PreferencesOperation<Gio.Cancellable>();
    public readonly sourceList = new SourceListState<Adw.ActionRow>();
    private overview: ReturnType<typeof createOverviewView> | null = null;
    private add: ReturnType<typeof createAddReviewView> | null = null;
    private details: ReturnType<typeof createSourceDetailsView> | null = null;
    private installFlow: InstallReviewFlow | null = null;
    private sourceActionFlow: SourceActionFlow | null = null;
    private windowLifecycle: PreferencesWindowLifecycle<Gio.Cancellable> | null = null;
    public selectedSource: SourceRow | null = null;
    public activeSubpage: Adw.NavigationPage | null = null;
    public shownSubpage: Adw.NavigationPage | null = null;
    private activeToast: Adw.Toast | null = null;

    public get overviewView(): ReturnType<typeof createOverviewView> {
        if (this.overview === null) {
            throw new Error('Preferences overview is not initialized.');
        }
        return this.overview;
    }
    private set overviewView(view: ReturnType<typeof createOverviewView>) {
        this.overview = view;
    }
    public get addView(): ReturnType<typeof createAddReviewView> {
        if (this.add === null) {
            throw new Error('Preferences add view is not initialized.');
        }
        return this.add;
    }
    private set addView(view: ReturnType<typeof createAddReviewView>) {
        this.add = view;
    }
    public get sourceDetailsView(): ReturnType<typeof createSourceDetailsView> {
        if (this.details === null) {
            throw new Error('Preferences source view is not initialized.');
        }
        return this.details;
    }
    private set sourceDetailsView(view: ReturnType<typeof createSourceDetailsView>) {
        this.details = view;
    }
    public get installReview(): InstallReviewFlow {
        if (this.installFlow === null) {
            throw new Error('Preferences install flow is not initialized.');
        }
        return this.installFlow;
    }
    private set installReview(flow: InstallReviewFlow) {
        this.installFlow = flow;
    }
    public get sourceFlow(): SourceActionFlow {
        if (this.sourceActionFlow === null) {
            throw new Error('Preferences source flow is not initialized.');
        }
        return this.sourceActionFlow;
    }
    private set sourceFlow(flow: SourceActionFlow) {
        this.sourceActionFlow = flow;
    }
    public get lifecycle(): PreferencesWindowLifecycle<Gio.Cancellable> {
        if (this.windowLifecycle === null) {
            throw new Error('Preferences lifecycle is not initialized.');
        }
        return this.windowLifecycle;
    }
    private set lifecycle(lifecycle: PreferencesWindowLifecycle<Gio.Cancellable>) {
        this.windowLifecycle = lifecycle;
    }

    // oxlint-disable-next-line typescript/no-deprecated -- GNOME 51 preferences use Adw.PreferencesWindow.
    public constructor(window: Adw.PreferencesWindow, isCurrentOwner: () => boolean = () => true) {
        this.window = window;
        this.isCurrentOwner = isCurrentOwner;
        this.initialize();
    }

    private initialize(): void {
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

    public openInstallReview(repositoryUrl: string): boolean {
        return openInstallReviewControl(
            createPreferencesUIControlPorts(this),
            this.activeSubpage,
            repositoryUrl,
            isValidRepositoryUrl,
            (message) => {
                this.clearReview(message);
            },
        );
    }

    public showInstallLinkRefusal(message: string): void {
        showInstallLinkRefusalControl(
            createPreferencesUIControlPorts(this),
            this.activeSubpage,
            message,
        );
    }

    public start(): void {
        this.lifecycle.start();
    }

    public get timer(): number {
        return this.lifecycle.timerId;
    }

    public get refreshIdle(): number {
        return this.lifecycle.refreshIdleId;
    }

    public pausePeriodicRefresh(): void {
        this.lifecycle.pausePeriodicRefresh();
    }

    public startPeriodicRefresh(): void {
        this.lifecycle.startPeriodicRefresh();
    }

    public handleCloseRequest(): boolean {
        return this.lifecycle.handleCloseRequest();
    }

    public showToast(title: string): void {
        showPreferencesToast(
            this.window,
            () => this.activeToast,
            (toast) => {
                this.activeToast = toast;
            },
            title,
        );
    }

    public handleApplyError(error: unknown): void {
        this.addView.reviewStatus.set_label(
            `Could not confirm installation. Do not retry automatically. ${plain(error)} Inspect with extstream list and extstream doctor.`,
        );
        this.operation.requestRefresh();
    }

    public get review(): InstallReviewFlow['reviewed'] {
        return this.installReview.reviewed;
    }

    public get sourceReview(): SourceActionFlow['reviewed'] {
        return this.sourceFlow.reviewed;
    }

    public syncApplySensitive(): void {
        this.installReview.syncApplySensitive();
    }

    public clearReview(message: string): void {
        this.installReview.clear(message);
    }

    public get busy(): boolean {
        return this.operation.busy;
    }
    public get applying(): boolean {
        return this.operation.applying;
    }
    public get closed(): boolean {
        return this.operation.isClosed;
    }
    public get operationKind(): OperationKind | null {
        return this.operation.kind;
    }
    public get cancellable(): Gio.Cancellable | null {
        return this.operation.cancellable;
    }
    public get refreshQueued(): boolean {
        return this.operation.hasQueuedRefresh;
    }
    public get popAfterApply(): boolean {
        return this.operation.hasQueuedPop;
    }

    public setBusy(busy: boolean): void {
        setPreferencesBusy(createPreferencesUIControlPorts(this), busy);
    }

    public cancelRead(message: string): void {
        cancelPreferencesRead(createPreferencesUIControlPorts(this), message);
    }

    public exclusive(
        kind: OperationKind,
        action: (cancellable: Gio.Cancellable) => Promise<void>,
    ): Promise<void> {
        return this.lifecycle.exclusive(kind, action);
    }

    public get rows(): Adw.ActionRow[] {
        return this.sourceList.rows;
    }
    public get rowSources(): SourceRow[] {
        return this.sourceList.sources;
    }
    public get snapshots(): ReadonlyMap<string, string> {
        return this.sourceList.sourceSnapshots;
    }
    public get sourceRowsByUuid(): ReadonlyMap<string, SourceRow> {
        return this.sourceList.sourceLookup;
    }

    public sourceResultTitle(uuid: string): string {
        const row =
            this.selectedSource?.uuid === uuid
                ? this.selectedSource
                : this.sourceRowsByUuid.get(uuid);
        if (row !== undefined) {
            return sourceTitle(row);
        }
        const [local] = uuid.split('@', 1);
        return local === undefined || local.length === 0 ? uuid : local;
    }

    private createSourceRow(row: SourceRow): Adw.ActionRow {
        return createSourceListRow<Adw.ActionRow>(createOverviewSourceRow, row, (source) => {
            this.openSource(this.sourceRowsByUuid.get(source.uuid) ?? source);
        });
    }

    public openSource(row: SourceRow): void {
        openSourceDetails(createPreferencesUIControlPorts(this), this.activeSubpage, row);
    }

    public popSubpage(): boolean {
        return popPreferencesSubpage(this.window, this.applying);
    }

    public leaveSubpage(page: Adw.NavigationPage): void {
        leavePreferencesSubpage(
            createPreferencesUIControlPorts(this),
            page,
            this.review,
            this.sourceReview,
            (message) => {
                this.clearReview(message);
            },
        );
    }

    public async refresh(): Promise<void> {
        await this.exclusive('refresh', async (cancellable) => {
            await refreshPreferencesSources(
                createPreferencesUIControlPorts(this),
                currentExecutablePath(),
                cancellable,
                this.isCurrentOwner,
                (row) => this.createSourceRow(row),
            );
        });
    }

    public previewInstall(): Promise<void> {
        return this.installReview.preview();
    }

    public applyInstall(): Promise<void> {
        return this.installReview.apply();
    }
}
