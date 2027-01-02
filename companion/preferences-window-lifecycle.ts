import type {
    CancellablePort,
    OperationKind,
    PreferencesOperation,
} from './preferences-operation.js';

const PERIODIC_REFRESH_SECONDS = 30;

export interface WindowLifecyclePagePort {
    set_can_pop: (canPop: boolean) => void;
}

export interface WindowLifecycleWindowPort {
    get_deletable: () => boolean;
    set_deletable: (deletable: boolean) => void;
}

export interface WindowLifecycleScheduler {
    idle_add: (callback: () => boolean) => number;
    remove: (sourceId: number) => void;
    timeout_add_seconds: (seconds: number, callback: () => boolean) => number;
}

export interface PreferencesLifecycleCallbacks<T extends CancellablePort = CancellablePort> {
    readonly createCancellable: () => T;
    readonly isCurrent: () => boolean;
    readonly onCloseRefused: () => void;
    readonly onDropReview: () => void;
    readonly onRefresh: () => void;
    readonly onSetBusy: (busy: boolean) => void;
    readonly onShowApplyStatus: () => void;
    readonly onPop: () => void;
}

export interface PreferencesWindowLifecyclePorts<T extends CancellablePort> {
    readonly createCancellable: () => T;
    readonly isCurrent: () => boolean;
    readonly onCloseRefused: () => void;
    readonly onDropReview: () => void;
    readonly onRefresh: () => void;
    readonly onSetBusy: (busy: boolean) => void;
    readonly onShowApplyStatus: () => void;
    readonly onPop: () => void;
    readonly pages: readonly WindowLifecyclePagePort[];
    readonly scheduler: WindowLifecycleScheduler;
    readonly window: WindowLifecycleWindowPort;
}

export class PreferencesWindowLifecycle<T extends CancellablePort> {
    private periodicSourceId = 0;
    private refreshIdleSourceId = 0;
    private readonly operation: PreferencesOperation<T>;
    private readonly ports: PreferencesWindowLifecyclePorts<T>;

    public constructor(
        operation: PreferencesOperation<T>,
        ports: PreferencesWindowLifecyclePorts<T>,
    ) {
        this.operation = operation;
        this.ports = ports;
    }

    public get timerId(): number {
        return this.periodicSourceId;
    }

    public get refreshIdleId(): number {
        return this.refreshIdleSourceId;
    }

    public start(): void {
        if (this.periodicSourceId !== 0 || this.operation.isClosed || !this.ports.isCurrent()) {
            return;
        }
        this.ports.onRefresh();
        this.startPeriodicRefresh();
    }

    public pausePeriodicRefresh(): void {
        if (this.periodicSourceId === 0) {
            return;
        }
        this.ports.scheduler.remove(this.periodicSourceId);
        this.periodicSourceId = 0;
    }

    public startPeriodicRefresh(): void {
        if (this.periodicSourceId !== 0 || this.operation.isClosed || !this.ports.isCurrent()) {
            return;
        }
        this.periodicSourceId = this.ports.scheduler.timeout_add_seconds(
            PERIODIC_REFRESH_SECONDS,
            () => {
                if (this.operation.isClosed || !this.ports.isCurrent()) {
                    return false;
                }
                this.ports.onRefresh();
                return true;
            },
        );
    }

    public handleCloseRequest(): boolean {
        if (!this.ports.isCurrent()) {
            return false;
        }
        if (this.operation.close() === 'refused') {
            this.ports.onCloseRefused();
            return true;
        }
        this.pausePeriodicRefresh();
        this.removeRefreshIdle();
        this.ports.onDropReview();
        return false;
    }

    public async exclusive(
        kind: OperationKind,
        action: (cancellable: T) => Promise<void>,
    ): Promise<void> {
        if (!this.ports.isCurrent()) {
            return;
        }
        const { operation } = this;
        const token = operation.begin(kind, this.ports.createCancellable());
        if (token === null) {
            return;
        }

        // This guards ordinary window close only; GNOME may still end the preferences service independently.
        const restoreDeletable = token.mutating ? this.disableMutationNavigation() : null;
        if (kind === 'apply' && this.ports.isCurrent()) {
            this.ports.onShowApplyStatus();
        }
        if (this.ports.isCurrent()) {
            this.ports.onSetBusy(true);
        }
        try {
            await action(token.cancellable);
        } finally {
            const requests = operation.finish(token);
            if (requests !== null && this.ports.isCurrent()) {
                if (restoreDeletable !== null) {
                    this.restoreMutationNavigation(restoreDeletable);
                }
                if (!operation.isClosed) {
                    this.ports.onSetBusy(false);
                    if (requests.refresh) {
                        this.scheduleRefreshIdle();
                    }
                    if (requests.pop) {
                        this.ports.onPop();
                    }
                }
            }
        }
    }

    private disableMutationNavigation(): boolean {
        const deletable = this.ports.window.get_deletable();
        this.ports.window.set_deletable(false);
        for (const page of this.ports.pages) {
            page.set_can_pop(false);
        }
        return deletable;
    }

    private restoreMutationNavigation(deletable: boolean): void {
        this.ports.window.set_deletable(deletable);
        for (const page of this.ports.pages) {
            page.set_can_pop(true);
        }
    }

    private scheduleRefreshIdle(): void {
        this.removeRefreshIdle();
        this.refreshIdleSourceId = this.ports.scheduler.idle_add(() => {
            this.refreshIdleSourceId = 0;
            if (!this.operation.isClosed && this.ports.isCurrent()) {
                this.ports.onRefresh();
            }
            return false;
        });
    }

    private removeRefreshIdle(): void {
        if (this.refreshIdleSourceId === 0) {
            return;
        }
        this.ports.scheduler.remove(this.refreshIdleSourceId);
        this.refreshIdleSourceId = 0;
    }
}
