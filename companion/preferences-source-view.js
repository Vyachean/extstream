import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import Pango from 'gi://Pango';
const REVIEW_MARGIN = 6;
const ACTION_SPACING = 8;
function appendReviewWidgets(group, widgets) {
    for (const widget of widgets) {
        group.add(widget);
    }
}
function createReviewGroup() {
    return new Adw.PreferencesGroup({
        description: 'Confirm the change to apply it.',
        title: 'Review change',
    });
}
function createReviewActions(callbacks) {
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
function createReviewWidgets(callbacks) {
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
function createSourceReview(callbacks) {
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
function createStopTrackingAction(callbacks) {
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
function createDetailActions(callbacks) {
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
function createDetailSummary() {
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
export function createSourceDetailsView(callbacks) {
    const detailPage = new Adw.PreferencesPage({ title: 'Extension details' });
    const { detailSummary, detailText, technicalExpander, technicalRow, technicalText } = createDetailSummary();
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
