import { sourceSnapshot } from './preferences-presentation.js';
export function createSourceListRow(createOverviewRow, source, onOpen) {
    return createOverviewRow(source, onOpen).row;
}
export class SourceListState {
    entries = [];
    byUuid = new Map();
    snapshots = new Map();
    get rows() {
        return this.entries.map((entry) => entry.row);
    }
    get sources() {
        return this.entries.map((entry) => entry.source);
    }
    get sourceLookup() {
        return this.byUuid;
    }
    get sourceSnapshots() {
        return this.snapshots;
    }
    fingerprint() {
        return JSON.stringify(this.entries
            .map(({ source }) => sourceSnapshot(source))
            .toSorted((left, right) => left.localeCompare(right)));
    }
    focusFallback(index, addButton) {
        return this.entries[Math.min(index, this.entries.length - 1)]?.row ?? addButton;
    }
    reconcile(incoming, port, titleFor, subtitleFor) {
        const previousFingerprint = this.fingerprint();
        const oldByUuid = new Map(this.entries.map((entry) => [entry.source.uuid, entry]));
        const incomingByUuid = new Map(incoming.map((source) => [source.uuid, source]));
        const removed = this.entries.filter((entry) => !incomingByUuid.has(entry.source.uuid));
        const removedFocusIndex = this.entries.findIndex((entry) => removed.includes(entry) && port.isFocused(entry.row));
        const ordered = [
            ...this.entries.flatMap((entry) => {
                const source = incomingByUuid.get(entry.source.uuid);
                return source === undefined ? [] : [{ row: entry.row, source }];
            }),
            ...incoming.flatMap((source) => oldByUuid.has(source.uuid) ? [] : [{ row: port.create(source), source }]),
        ];
        for (const entry of ordered) {
            entry.row.set_title(titleFor(entry.source));
            entry.row.set_subtitle(subtitleFor(entry.source));
        }
        for (const entry of removed) {
            port.remove(entry.row);
        }
        for (const entry of ordered) {
            if (!oldByUuid.has(entry.source.uuid)) {
                port.add(entry.row);
            }
        }
        this.entries = ordered;
        this.byUuid = new Map(incoming.map((source) => [source.uuid, source]));
        this.snapshots = new Map(incoming.map((source) => [source.uuid, sourceSnapshot(source)]));
        return {
            nextFingerprint: this.fingerprint(),
            previousFingerprint,
            removedFocusIndex,
        };
    }
}
