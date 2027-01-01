import type { SourceRow } from './client-views.js';
import { sourceSnapshot } from './preferences-presentation.js';

export function createSourceListRow<Row extends SourceListRow>(
    createOverviewRow: (
        source: SourceRow,
        onOpen: (source: SourceRow) => void,
    ) => { readonly row: Row; readonly source: SourceRow },
    source: SourceRow,
    onOpen: (source: SourceRow) => void,
): Row {
    return createOverviewRow(source, onOpen).row;
}

export interface SourceListFocusable {
    grab_focus: () => boolean;
}

export interface SourceListRow extends SourceListFocusable {
    set_subtitle: (value: string) => void;
    set_title: (value: string) => void;
}

export interface SourceListEntry<Row extends SourceListRow> {
    readonly row: Row;
    readonly source: SourceRow;
}

export interface SourceListPort<Row extends SourceListRow> {
    readonly add: (row: Row) => void;
    readonly create: (source: SourceRow) => Row;
    readonly isFocused: (row: Row) => boolean;
    readonly remove: (row: Row) => void;
}

export interface SourceListChange {
    readonly nextFingerprint: string;
    readonly previousFingerprint: string;
    readonly removedFocusIndex: number;
}

export class SourceListState<Row extends SourceListRow> {
    private entries: SourceListEntry<Row>[] = [];
    private byUuid = new Map<string, SourceRow>();
    private snapshots = new Map<string, string>();

    public get rows(): Row[] {
        return this.entries.map((entry) => entry.row);
    }

    public get sources(): SourceRow[] {
        return this.entries.map((entry) => entry.source);
    }

    public get sourceLookup(): ReadonlyMap<string, SourceRow> {
        return this.byUuid;
    }

    public get sourceSnapshots(): ReadonlyMap<string, string> {
        return this.snapshots;
    }

    public fingerprint(): string {
        return JSON.stringify(
            this.entries
                .map(({ source }) => sourceSnapshot(source))
                .toSorted((left, right) => left.localeCompare(right)),
        );
    }

    public focusFallback<Target extends SourceListFocusable>(
        index: number,
        addButton: Target,
    ): Row | Target {
        return this.entries[Math.min(index, this.entries.length - 1)]?.row ?? addButton;
    }

    public reconcile(
        incoming: readonly SourceRow[],
        port: SourceListPort<Row>,
        titleFor: (source: SourceRow) => string,
        subtitleFor: (source: SourceRow) => string,
    ): SourceListChange {
        const previousFingerprint = this.fingerprint();
        const oldByUuid = new Map(this.entries.map((entry) => [entry.source.uuid, entry]));
        const incomingByUuid = new Map(incoming.map((source) => [source.uuid, source]));
        const removed = this.entries.filter((entry) => !incomingByUuid.has(entry.source.uuid));
        const removedFocusIndex = this.entries.findIndex(
            (entry) => removed.includes(entry) && port.isFocused(entry.row),
        );
        const ordered = [
            ...this.entries.flatMap((entry) => {
                const source = incomingByUuid.get(entry.source.uuid);
                return source === undefined ? [] : [{ row: entry.row, source }];
            }),
            ...incoming.flatMap((source) =>
                oldByUuid.has(source.uuid) ? [] : [{ row: port.create(source), source }],
            ),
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
