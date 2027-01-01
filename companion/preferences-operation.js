export class PreferencesOperation {
    current = null;
    closed = false;
    refreshQueued = false;
    popQueued = false;
    get busy() {
        return this.current !== null;
    }
    get applying() {
        return this.current?.mutating ?? false;
    }
    get kind() {
        return this.current?.kind ?? null;
    }
    get cancellable() {
        return this.current?.cancellable ?? null;
    }
    get isClosed() {
        return this.closed;
    }
    get hasQueuedRefresh() {
        return this.refreshQueued;
    }
    get hasQueuedPop() {
        return this.popQueued;
    }
    begin(kind, cancellable) {
        if (this.closed) {
            return null;
        }
        if (this.current !== null) {
            if (kind === 'refresh') {
                this.refreshQueued = true;
            }
            return null;
        }
        const token = {
            cancellable,
            kind,
            mutating: kind === 'apply' || kind === 'source-apply',
        };
        this.current = token;
        return token;
    }
    finish(token) {
        if (this.current !== token) {
            return null;
        }
        this.current = null;
        if (this.closed) {
            this.refreshQueued = false;
            this.popQueued = false;
            return { pop: false, refresh: false };
        }
        const requests = { pop: this.popQueued, refresh: this.refreshQueued };
        this.refreshQueued = false;
        this.popQueued = false;
        return requests;
    }
    requestRefresh() {
        if (!this.closed) {
            this.refreshQueued = true;
        }
    }
    requestPop() {
        if (!this.closed) {
            this.popQueued = true;
        }
    }
    close() {
        if (this.applying) {
            return 'refused';
        }
        this.closed = true;
        this.refreshQueued = false;
        this.popQueued = false;
        this.current?.cancellable.cancel();
        return 'closed';
    }
}
