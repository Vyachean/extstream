export type OperationKind = 'refresh' | 'preview' | 'source-preview' | 'apply' | 'source-apply';

export interface CancellablePort {
    cancel: () => void;
}

export interface OperationToken<T extends CancellablePort> {
    readonly kind: OperationKind;
    readonly cancellable: T;
    readonly mutating: boolean;
}

export interface FinishRequests {
    readonly refresh: boolean;
    readonly pop: boolean;
}

export class PreferencesOperation<T extends CancellablePort> {
    private current: OperationToken<T> | null = null;
    private closed = false;
    private refreshQueued = false;
    private popQueued = false;

    public get busy(): boolean {
        return this.current !== null;
    }
    public get applying(): boolean {
        return this.current?.mutating ?? false;
    }
    public get kind(): OperationKind | null {
        return this.current?.kind ?? null;
    }
    public get cancellable(): T | null {
        return this.current?.cancellable ?? null;
    }
    public get isClosed(): boolean {
        return this.closed;
    }
    public get hasQueuedRefresh(): boolean {
        return this.refreshQueued;
    }
    public get hasQueuedPop(): boolean {
        return this.popQueued;
    }

    public begin(kind: OperationKind, cancellable: T): OperationToken<T> | null {
        if (this.closed) {
            return null;
        }
        if (this.current !== null) {
            if (kind === 'refresh') {
                this.refreshQueued = true;
            }
            return null;
        }
        const token: OperationToken<T> = {
            cancellable,
            kind,
            mutating: kind === 'apply' || kind === 'source-apply',
        };
        this.current = token;
        return token;
    }

    public finish(token: OperationToken<T>): FinishRequests | null {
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

    public requestRefresh(): void {
        if (!this.closed) {
            this.refreshQueued = true;
        }
    }

    public requestPop(): void {
        if (!this.closed) {
            this.popQueued = true;
        }
    }

    public close(): 'refused' | 'closed' {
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
