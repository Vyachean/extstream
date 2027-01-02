// Compile-only composition with the GNOME 51 declarations; this file is never emitted or run.
import type { SourceRow } from '../../companion/client-views.js';
import {
    createOverviewView,
    createSourceRow,
    type OverviewCallbacks,
} from '../../companion/preferences-overview.js';
import {
    createPreferencesRefreshView,
    reconcilePreferencesRefresh,
    type PreferencesRefreshCallbacks,
    type PreferencesRefreshState,
} from '../../companion/preferences-refresh.js';
import {
    createSourceDetailsView,
    type SourceViewCallbacks,
} from '../../companion/preferences-source-view.js';
import {
    createSourceListRow,
    type SourceListPort,
} from '../../companion/preferences-source-list.js';

/** @kniptypecheck Compile-only GNOME 51 type composition fixture. */
export function composeProductionRefresh(
    rows: readonly SourceRow[],
    overviewCallbacks: OverviewCallbacks,
    detailsCallbacks: SourceViewCallbacks,
    refreshCallbacks: PreferencesRefreshCallbacks<ReturnType<typeof createSourceRow>['row']>,
    refreshState: PreferencesRefreshState<ReturnType<typeof createSourceRow>['row']>,
    onOpen: (source: SourceRow) => void,
): void {
    const overview = createOverviewView(overviewCallbacks);
    const details = createSourceDetailsView(detailsCallbacks);
    const list: Omit<SourceListPort<ReturnType<typeof createSourceRow>['row']>, 'isFocused'> = {
        add: (row) => {
            overview.group.add(row);
        },
        create: (source) => createSourceListRow(createSourceRow, source, onOpen),
        remove: (row) => {
            overview.group.remove(row);
        },
    };
    const view = createPreferencesRefreshView(overview, details, list);
    reconcilePreferencesRefresh(rows, view, refreshCallbacks, refreshState);
}
