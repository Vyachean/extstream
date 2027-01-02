import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import Pango from 'gi://Pango';
import type { SourceAction } from './client-review.js';

export interface SourceViewCallbacks {
    readonly onAction: (action: SourceAction) => void;
    readonly onConfirm: () => void;
    readonly onCancel: () => void;
    readonly onCancelPreview: () => void;
}

interface SourceReviewView {
    readonly sourceCancel: Gtk.Button;
    readonly sourceConfirm: Gtk.Button;
    readonly sourceGroup: Adw.PreferencesGroup;
    readonly sourcePreviewCancel: Gtk.Button;
    readonly sourceReviewLabel: Gtk.Label;
    readonly sourceReviewStatus: Gtk.Label;
    readonly sourceTechnical: Adw.ExpanderRow;
    readonly sourceTechnicalText: Gtk.Label;
}

interface ReviewWidgets extends Omit<SourceReviewView, 'sourceGroup'> {
    readonly sourceActions: Gtk.Box;
}

interface DetailActionsView {
    readonly detailActions: Adw.PreferencesGroup;
    readonly detailAuto: Gtk.Button;
    readonly detailAutoRow: Adw.ActionRow;
    readonly detailDanger: Adw.PreferencesGroup;
    readonly detailNotify: Gtk.Button;
    readonly detailNotifyRow: Adw.ActionRow;
    readonly detailRemove: Gtk.Button;
    readonly detailRemoveRow: Adw.ActionRow;
}

export interface SourceDetailsView extends SourceReviewView, DetailActionsView {
    readonly detailPage: Adw.PreferencesPage;
    readonly detailSummary: Adw.PreferencesGroup;
    readonly detailText: Gtk.Label;
    readonly headerBar: Adw.HeaderBar;
    readonly navigationPage: Adw.NavigationPage;
    readonly technicalExpander: Adw.ExpanderRow;
    readonly technicalRow: Adw.PreferencesRow;
    readonly technicalText: Gtk.Label;
    readonly toolbarView: Adw.ToolbarView;
}

const REVIEW_MARGIN = 6;
const ACTION_SPACING = 8;

function appendReviewWidgets(group: Adw.PreferencesGroup, widgets: readonly Gtk.Widget[]): void {
    for (const widget of widgets) {
        group.add(widget);
    }
}

function createReviewGroup(): Adw.PreferencesGroup {
    return new Adw.PreferencesGroup({
        description: 'Confirm the change to apply it.',
        title: 'Review change',
    });
}

function createReviewActions(callbacks: SourceViewCallbacks): {
    sourceActions: Gtk.Box;
    sourceCancel: Gtk.Button;
    sourceConfirm: Gtk.Button;
} {
    const sourceConfirm = new Gtk.Button({
        label: 'Confirm change',
        sensitive: false,
        visible: false,
    });
    sourceConfirm.connect('clicked', callbacks.onConfirm);
    const sourceCancel = new Gtk.Button({ label: 'Cancel', sensitive: false, visible: false });
    sourceCancel.connect('clicked', callbacks.onCancel);
    const sourceActions = new Gtk.Box({
        halign: Gtk.Align.END,
        orientation: Gtk.Orientation.HORIZONTAL,
        spacing: ACTION_SPACING,
    });
    sourceActions.append(sourceCancel);
    sourceActions.append(sourceConfirm);
    return { sourceActions, sourceCancel, sourceConfirm };
}

function createReviewWidgets(callbacks: SourceViewCallbacks): ReviewWidgets {
    const sourceReviewLabel = new Gtk.Label({
        label: '',
        margin_bottom: REVIEW_MARGIN,
        margin_top: REVIEW_MARGIN,
        selectable: true,
        use_markup: false,
        wrap: true,
        xalign: 0,
    });
    const sourceReviewStatus = new Gtk.Label({
        label: '',
        selectable: true,
        use_markup: false,
        visible: false,
        wrap: true,
        xalign: 0,
    });
    const sourceTechnical = new Adw.ExpanderRow({ title: 'Technical details', visible: false });
    const sourceTechnicalText = new Gtk.Label({
        hexpand: true,
        selectable: true,
        use_markup: false,
        wrap: true,
        wrap_mode: Pango.WrapMode.WORD_CHAR,
        xalign: 0,
    });
    sourceTechnical.add_row(new Adw.PreferencesRow({ child: sourceTechnicalText }));
    const { sourceActions, sourceCancel, sourceConfirm } = createReviewActions(callbacks);
    const sourcePreviewCancel = new Gtk.Button({
        halign: Gtk.Align.START,
        label: 'Cancel preview',
        visible: false,
    });
    sourcePreviewCancel.connect('clicked', callbacks.onCancelPreview);
    return {
        sourceActions,
        sourceCancel,
        sourceConfirm,
        sourcePreviewCancel,
        sourceReviewLabel,
        sourceReviewStatus,
        sourceTechnical,
        sourceTechnicalText,
    };
}

function createSourceReview(callbacks: SourceViewCallbacks): SourceReviewView {
    const sourceGroup = createReviewGroup();
    const widgets = createReviewWidgets(callbacks);
    appendReviewWidgets(sourceGroup, [
        widgets.sourceReviewLabel,
        widgets.sourceReviewStatus,
        widgets.sourceTechnical,
        widgets.sourceActions,
        widgets.sourcePreviewCancel,
    ]);
    sourceGroup.set_visible(false);
    return {
        sourceCancel: widgets.sourceCancel,
        sourceConfirm: widgets.sourceConfirm,
        sourceGroup,
        sourcePreviewCancel: widgets.sourcePreviewCancel,
        sourceReviewLabel: widgets.sourceReviewLabel,
        sourceReviewStatus: widgets.sourceReviewStatus,
        sourceTechnical: widgets.sourceTechnical,
        sourceTechnicalText: widgets.sourceTechnicalText,
    };
}

function createStopTrackingAction(callbacks: SourceViewCallbacks): {
    detailDanger: Adw.PreferencesGroup;
    detailRemove: Gtk.Button;
    detailRemoveRow: Adw.ActionRow;
} {
    const detailDanger = new Adw.PreferencesGroup({ title: 'Stop tracking' });
    const detailRemove = new Gtk.Button({
        css_classes: ['destructive-action'],
        label: 'Stop tracking…',
    });
    const detailRemoveRow = new Adw.ActionRow({
        subtitle: 'Keeps the installed extension files and settings.',
        title: 'Remove this source',
        use_markup: false,
    });
    detailRemoveRow.add_suffix(detailRemove);
    detailRemoveRow.set_activatable_widget(detailRemove);
    detailRemove.connect('clicked', () => {
        callbacks.onAction('remove');
    });
    detailDanger.add(detailRemoveRow);
    return { detailDanger, detailRemove, detailRemoveRow };
}

function createDetailActions(callbacks: SourceViewCallbacks): DetailActionsView {
    const detailActions = new Adw.PreferencesGroup({
        description: 'Choose how future verified releases are delivered.',
        title: 'Update mode',
    });
    const detailNotify = new Gtk.Button({ label: 'Choose', valign: Gtk.Align.CENTER });
    const detailAuto = new Gtk.Button({ label: 'Choose', valign: Gtk.Align.CENTER });
    const detailNotifyRow = new Adw.ActionRow({
        subtitle: 'Ask before installing future releases.',
        title: 'Notify me',
        use_markup: false,
    });
    const detailAutoRow = new Adw.ActionRow({
        subtitle: 'Install eligible verified releases during scheduled checks.',
        title: 'Apply automatically',
        use_markup: false,
    });
    detailNotifyRow.add_suffix(detailNotify);
    detailAutoRow.add_suffix(detailAuto);
    detailNotifyRow.set_activatable_widget(detailNotify);
    detailAutoRow.set_activatable_widget(detailAuto);
    detailNotify.connect('clicked', () => {
        callbacks.onAction('notify');
    });
    detailAuto.connect('clicked', () => {
        callbacks.onAction('auto');
    });
    detailActions.add(detailNotifyRow);
    detailActions.add(detailAutoRow);
    const { detailDanger, detailRemove, detailRemoveRow } = createStopTrackingAction(callbacks);
    return {
        detailActions,
        detailAuto,
        detailAutoRow,
        detailDanger,
        detailNotify,
        detailNotifyRow,
        detailRemove,
        detailRemoveRow,
    };
}

function createDetailSummary(): {
    detailSummary: Adw.PreferencesGroup;
    detailText: Gtk.Label;
    technicalExpander: Adw.ExpanderRow;
    technicalRow: Adw.PreferencesRow;
    technicalText: Gtk.Label;
} {
    const detailSummary = new Adw.PreferencesGroup({ title: 'Extension' });
    const detailText = new Gtk.Label({
        selectable: true,
        use_markup: false,
        wrap: true,
        xalign: 0,
    });
    const technicalExpander = new Adw.ExpanderRow({ title: 'Technical details' });
    const technicalText = new Gtk.Label({
        hexpand: true,
        selectable: true,
        use_markup: false,
        wrap: true,
        wrap_mode: Pango.WrapMode.WORD_CHAR,
        xalign: 0,
    });
    const technicalRow = new Adw.PreferencesRow({ child: technicalText, title: 'Source identity' });
    technicalExpander.add_row(technicalRow);
    detailSummary.add(detailText);
    detailSummary.add(technicalExpander);
    return { detailSummary, detailText, technicalExpander, technicalRow, technicalText };
}

export function createSourceDetailsView(callbacks: SourceViewCallbacks): SourceDetailsView {
    const detailPage = new Adw.PreferencesPage({ title: 'Extension details' });
    const { detailSummary, detailText, technicalExpander, technicalRow, technicalText } =
        createDetailSummary();
    const actions = createDetailActions(callbacks);
    detailPage.add(detailSummary);
    detailPage.add(actions.detailActions);
    const review = createSourceReview(callbacks);
    detailPage.add(review.sourceGroup);
    detailPage.add(actions.detailDanger);
    const toolbarView = new Adw.ToolbarView();
    const headerBar = new Adw.HeaderBar();
    toolbarView.add_top_bar(headerBar);
    toolbarView.set_content(detailPage);
    const navigationPage = new Adw.NavigationPage({
        child: toolbarView,
        title: 'Extension details',
    });
    return {
        detailActions: actions.detailActions,
        detailAuto: actions.detailAuto,
        detailAutoRow: actions.detailAutoRow,
        detailDanger: actions.detailDanger,
        detailNotify: actions.detailNotify,
        detailNotifyRow: actions.detailNotifyRow,
        detailPage,
        detailRemove: actions.detailRemove,
        detailRemoveRow: actions.detailRemoveRow,
        detailSummary,
        detailText,
        headerBar,
        navigationPage,
        sourceCancel: review.sourceCancel,
        sourceConfirm: review.sourceConfirm,
        sourceGroup: review.sourceGroup,
        sourcePreviewCancel: review.sourcePreviewCancel,
        sourceReviewLabel: review.sourceReviewLabel,
        sourceReviewStatus: review.sourceReviewStatus,
        sourceTechnical: review.sourceTechnical,
        sourceTechnicalText: review.sourceTechnicalText,
        technicalExpander,
        technicalRow,
        technicalText,
        toolbarView,
    };
}
