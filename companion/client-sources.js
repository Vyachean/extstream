import GLib from 'gi://GLib';
const GRACE_PERIOD_MS = 100;
export class TrackedSources {
    observer;
    constructor(observer) {
        this.observer = observer;
    }
    add(sources, milliseconds, callback) {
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
    remove(id, sources) {
        if (id === 0 || !sources.delete(id)) {
            return;
        }
        GLib.Source.remove(id);
        this.observer?.removed(id);
    }
    removeAll(sources) {
        for (const id of sources) {
            GLib.Source.remove(id);
            this.observer?.removed(id);
        }
        sources.clear();
    }
    async settleGrace(operation, sources) {
        let graceId = 0;
        await Promise.race([
            operation.catch(() => null),
            new Promise((resolve) => {
                graceId = this.add(sources, GRACE_PERIOD_MS, resolve);
            }),
        ]);
        this.remove(graceId, sources);
    }
}
