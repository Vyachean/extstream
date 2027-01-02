import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import { sourceSummary, sourceTitle } from './client.js';
import type { SourceRow } from './client-views.js';
import type {
    createSourceListRow,
    SourceListRow,
    SourceListState,
} from './preferences-source-list.js';

type Assert<T extends true> = T;
type IsAssignable<From, To> = From extends To ? true : false;

export interface OverviewCallbacks {
    readonly onRefresh: () => void;
    readonly onAdd: () => void;
    readonly onCancel: () => void;
}

const OVERVIEW_MARGIN = 8;
const HEADER_SPACING = 6;

export function createSourceRow(
    row: SourceRow,
    onOpen: (row: SourceRow) => void,
): { readonly row: Adw.ActionRow; readonly source: SourceRow } {
    const item = new Adw.ActionRow({ use_markup: false });
    item.set_title(sourceTitle(row));
    item.set_subtitle(sourceSummary(row));
    item.set_title_lines(1);
    item.set_subtitle_lines(1);
    item.set_tooltip_text(`${sourceTitle(row)}\n${sourceSummary(row)}`);
    item.add_suffix(new Gtk.Image({ icon_name: 'go-next-symbolic', valign: Gtk.Align.CENTER }));
    item.set_activatable(true);
    item.connect('activated', () => {
        onOpen(row);
    });
    return { row: item, source: row };
}

type ExtractedOverviewRow = ReturnType<
    typeof createSourceListRow<ReturnType<typeof createSourceRow>['row']>
>;

/** @kniptypecheck Compile-time relationship check; no runtime consumer exists. */
export type OverviewSourceListCompositionCheck = [
    Assert<IsAssignable<ReturnType<typeof createSourceRow>['row'], Adw.ActionRow>>,
    Assert<IsAssignable<ExtractedOverviewRow, Adw.ActionRow>>,
    Assert<IsAssignable<SourceListState<ExtractedOverviewRow>['rows'][number], Adw.ActionRow>>,
    Assert<IsAssignable<ExtractedOverviewRow, SourceListRow>>,
];

function createOverviewButtons(callbacks: OverviewCallbacks): {
    readonly addButton: Gtk.Button;
    readonly header: Gtk.Box;
    readonly retry: Gtk.Button;
} {
    const retry = new Gtk.Button({
        icon_name: 'view-refresh-symbolic',
        tooltip_text: 'Refresh extension list',
    });
    retry.update_property([Gtk.AccessibleProperty.LABEL], ['Refresh extension list']);
    retry.connect('clicked', callbacks.onRefresh);
    const addButton = new Gtk.Button({ label: 'Add extension…' });
    addButton.add_css_class('suggested-action');
    addButton.connect('clicked', callbacks.onAdd);
    const header = new Gtk.Box({
        orientation: Gtk.Orientation.HORIZONTAL,
        spacing: HEADER_SPACING,
    });
    header.append(addButton);
    header.append(retry);
    return { addButton, header, retry };
}

function createOverviewContent(callbacks: OverviewCallbacks): {
    readonly addButton: Gtk.Button;
    readonly cancelButton: Gtk.Button;
    readonly emptyGuidance: Gtk.Label;
    readonly group: Adw.PreferencesGroup;
    readonly retry: Gtk.Button;
    readonly status: Gtk.Label;
} {
    const group = new Adw.PreferencesGroup({ title: 'Tracked extensions' });
    const status = new Gtk.Label({
        label: 'Loading tracked sources…',
        selectable: true,
        use_markup: false,
        wrap: true,
        xalign: 0,
    });
    status.set_margin_top(OVERVIEW_MARGIN);
    status.set_margin_bottom(OVERVIEW_MARGIN);
    const { retry, addButton, header } = createOverviewButtons(callbacks);
    group.set_header_suffix(header);
    const emptyGuidance = new Gtk.Label({
        label: 'No tracked extensions yet. Choose “Add extension…” to review a GitHub release.',
        selectable: true,
        use_markup: false,
        visible: false,
        wrap: true,
        xalign: 0,
    });
    emptyGuidance.set_margin_top(OVERVIEW_MARGIN);
    emptyGuidance.set_margin_bottom(OVERVIEW_MARGIN);
    const cancelButton = new Gtk.Button({
        halign: Gtk.Align.START,
        label: 'Cancel',
        sensitive: false,
        visible: false,
    });
    cancelButton.connect('clicked', callbacks.onCancel);
    group.add(emptyGuidance);
    group.add(status);
    group.add(cancelButton);
    return { addButton, cancelButton, emptyGuidance, group, retry, status };
}

export function createOverviewView(callbacks: OverviewCallbacks): {
    readonly addButton: Gtk.Button;
    readonly cancelButton: Gtk.Button;
    readonly emptyGuidance: Gtk.Label;
    readonly group: Adw.PreferencesGroup;
    readonly page: Adw.PreferencesPage;
    readonly retry: Gtk.Button;
    readonly status: Gtk.Label;
} {
    const page = new Adw.PreferencesPage({ icon_name: 'view-list-symbolic', title: 'Extensions' });
    const content = createOverviewContent(callbacks);
    page.add(content.group);
    return {
        addButton: content.addButton,
        cancelButton: content.cancelButton,
        emptyGuidance: content.emptyGuidance,
        group: content.group,
        page,
        retry: content.retry,
        status: content.status,
    };
}
