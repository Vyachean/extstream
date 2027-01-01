const PERIODIC_REFRESH_SECONDS = 30;
export class PreferencesWindowLifecycle {
    periodicSourceId = 0;
    refreshIdleSourceId = 0;
    operation;
    ports;
    constructor(operation, ports) {
        this.operation = operation;
        this.ports = ports;
    }
    get timerId() {
        return this.periodicSourceId;
    }
    get refreshIdleId() {
        return this.refreshIdleSourceId;
    }
    start() {
        if (this.periodicSourceId !== 0 || this.operation.isClosed || !this.ports.isCurrent()) {
            return;
        }
        this.ports.onRefresh();
        this.startPeriodicRefresh();
    }
    pausePeriodicRefresh() {
        if (this.periodicSourceId === 0) {
            return;
        }
        this.ports.scheduler.remove(this.periodicSourceId);
        this.periodicSourceId = 0;
    }
    startPeriodicRefresh() {
        if (this.periodicSourceId !== 0 || this.operation.isClosed || !this.ports.isCurrent()) {
            return;
        }
        this.periodicSourceId = this.ports.scheduler.timeout_add_seconds(PERIODIC_REFRESH_SECONDS, () => {
            if (this.operation.isClosed || !this.ports.isCurrent()) {
                return false;
            }
            this.ports.onRefresh();
            return true;
        });
    }
    handleCloseRequest() {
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
    async exclusive(kind, action) {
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
        }
        finally {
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
    disableMutationNavigation() {
        const deletable = this.ports.window.get_deletable();
        this.ports.window.set_deletable(false);
        for (const page of this.ports.pages) {
            page.set_can_pop(false);
        }
        return deletable;
    }
    restoreMutationNavigation(deletable) {
        this.ports.window.set_deletable(deletable);
        for (const page of this.ports.pages) {
            page.set_can_pop(true);
        }
    }
    scheduleRefreshIdle() {
        this.removeRefreshIdle();
        this.refreshIdleSourceId = this.ports.scheduler.idle_add(() => {
            this.refreshIdleSourceId = 0;
            if (!this.operation.isClosed && this.ports.isCurrent()) {
                this.ports.onRefresh();
            }
            return false;
        });
    }
    removeRefreshIdle() {
        if (this.refreshIdleSourceId === 0) {
            return;
        }
        this.ports.scheduler.remove(this.refreshIdleSourceId);
        this.refreshIdleSourceId = 0;
    }
}
