import GLib from 'gi://GLib';

export interface SourceObserver {
    readonly created: (id: number) => void;
    readonly removed: (id: number) => void;
}

const GRACE_PERIOD_MS = 100;

export class TrackedSources {
    private readonly observer: SourceObserver | undefined;

    public constructor(observer: SourceObserver | undefined) {
        this.observer = observer;
    }

    public add(sources: Set<number>, milliseconds: number, callback: () => void): number {
        let id = 0;
        id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, milliseconds, () => {
            sources.delete(id);
            this.observer?.removed(id);
            callback();
            return GLib.SOURCE_REMOVE;
        });
        sources.add(id);
        this.observer?.created(id);
        return id;
    }

    public remove(id: number, sources: Set<number>): void {
        if (id === 0 || !sources.delete(id)) {
            return;
        }
        GLib.Source.remove(id);
        this.observer?.removed(id);
    }

    public removeAll(sources: Set<number>): void {
        for (const id of sources) {
            GLib.Source.remove(id);
            this.observer?.removed(id);
        }
        sources.clear();
    }

    public async settleGrace(operation: Promise<string>, sources: Set<number>): Promise<void> {
        let graceId = 0;
        await Promise.race([
            operation.catch(() => null),
            new Promise<void>((resolve) => {
                graceId = this.add(sources, GRACE_PERIOD_MS, resolve);
            }),
        ]);
        this.remove(graceId, sources);
    }
}
