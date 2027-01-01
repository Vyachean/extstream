import Adw from 'gi://Adw';
import Gtk from 'gi://Gtk';
import Pango from 'gi://Pango';

export interface AddViewCallbacks {
    readonly onUrlChanged: () => void;
    readonly onPreview: () => void;
    readonly onCancelPreview: () => void;
    readonly onChoiceChanged: () => void;
    readonly onApply: () => void;
    readonly onCancelReview: () => void;
}

const REVIEW_MARGIN = 6;
const ACTION_SPACING = 8;

interface ReviewText {
    readonly reviewLabel: Gtk.Label;
    readonly reviewTechnical: Adw.ExpanderRow;
    readonly reviewTechnicalText: Gtk.Label;
}

interface ModeChoices {
    readonly autoChoice: Gtk.CheckButton;
    readonly autoRow: Adw.ActionRow;
    readonly notifyChoice: Gtk.CheckButton;
    readonly notifyRow: Adw.ActionRow;
}

interface AddGroupView {
    readonly addCancelButton: Gtk.Button;
    readonly applyButton: Gtk.Button;
    readonly autoChoice: Gtk.CheckButton;
    readonly autoRow: Adw.ActionRow;
    readonly cancelReviewButton: Gtk.Button;
    readonly group: Adw.PreferencesGroup;
    readonly notifyChoice: Gtk.CheckButton;
    readonly notifyRow: Adw.ActionRow;
    readonly previewButton: Gtk.Button;
    readonly reviewLabel: Gtk.Label;
    readonly reviewStatus: Gtk.Label;
    readonly reviewTechnical: Adw.ExpanderRow;
    readonly reviewTechnicalText: Gtk.Label;
    readonly url: Adw.EntryRow;
    readonly urlMessage: Gtk.Label;
}

export interface AddReviewView extends AddGroupView {
    readonly headerBar: Adw.HeaderBar;
    readonly navigationPage: Adw.NavigationPage;
    readonly page: Adw.PreferencesPage;
    readonly toolbarView: Adw.ToolbarView;
}

function createReviewText(): ReviewText {
    const reviewLabel = new Gtk.Label({
        label: '',
        selectable: true,
        use_markup: false,
        visible: false,
        wrap: true,
        xalign: 0,
    });
    reviewLabel.set_margin_top(REVIEW_MARGIN);
    reviewLabel.set_margin_bottom(REVIEW_MARGIN);
    const reviewTechnical = new Adw.ExpanderRow({ title: 'Technical details', visible: false });
    const reviewTechnicalText = new Gtk.Label({
        hexpand: true,
        selectable: true,
        use_markup: false,
        wrap: true,
        wrap_mode: Pango.WrapMode.WORD_CHAR,
        xalign: 0,
    });
    reviewTechnical.add_row(new Adw.PreferencesRow({ child: reviewTechnicalText }));
    return { reviewLabel, reviewTechnical, reviewTechnicalText };
}

function createModeChoices(callbacks: AddViewCallbacks): ModeChoices {
    const notifyChoice = new Gtk.CheckButton();
    const autoChoice = new Gtk.CheckButton();
    autoChoice.set_group(notifyChoice);
    notifyChoice.connect('toggled', callbacks.onChoiceChanged);
    autoChoice.connect('toggled', callbacks.onChoiceChanged);
    const notifyRow = new Adw.ActionRow({
        subtitle: 'Ask before future deliveries.',
        title: 'Notify me (recommended)',
        use_markup: false,
        visible: false,
    });
    notifyRow.add_suffix(notifyChoice);
    notifyRow.set_activatable_widget(notifyChoice);
    const autoRow = new Adw.ActionRow({
        subtitle: 'Authorize future verified releases during scheduled checks.',
        title: 'Apply automatically',
        use_markup: false,
        visible: false,
    });
    autoRow.add_suffix(autoChoice);
    autoRow.set_activatable_widget(autoChoice);
    return { autoChoice, autoRow, notifyChoice, notifyRow };
}

interface AddActionsView {
    readonly addCancelButton: Gtk.Button;
    readonly applyButton: Gtk.Button;
    readonly cancelReviewButton: Gtk.Button;
    readonly previewButton: Gtk.Button;
    readonly reviewStatus: Gtk.Label;
}

function createPreviewControls(
    group: Adw.PreferencesGroup,
    callbacks: AddViewCallbacks,
): Pick<AddActionsView, 'addCancelButton' | 'previewButton'> {
    const previewButton = new Gtk.Button({ label: 'Review release' });
    previewButton.add_css_class('suggested-action');
    previewButton.connect('clicked', callbacks.onPreview);
    const addCancelButton = new Gtk.Button({ label: 'Cancel', visible: false });
    addCancelButton.connect('clicked', callbacks.onCancelPreview);
    const previewActions = new Gtk.Box({
        halign: Gtk.Align.END,
        orientation: Gtk.Orientation.HORIZONTAL,
        spacing: ACTION_SPACING,
    });
    previewActions.append(addCancelButton);
    previewActions.append(previewButton);
    group.add(previewActions);
    return { addCancelButton, previewButton };
}

function createReviewControls(
    group: Adw.PreferencesGroup,
    callbacks: AddViewCallbacks,
): Pick<AddActionsView, 'applyButton' | 'cancelReviewButton' | 'reviewStatus'> {
    const applyButton = new Gtk.Button({
        halign: Gtk.Align.START,
        label: 'Add extension',
        sensitive: false,
        visible: false,
    });
    applyButton.add_css_class('suggested-action');
    applyButton.connect('clicked', callbacks.onApply);
    const cancelReviewButton = new Gtk.Button({
        label: 'Cancel review',
        sensitive: false,
        visible: false,
    });
    cancelReviewButton.connect('clicked', callbacks.onCancelReview);
    const addActions = new Gtk.Box({
        halign: Gtk.Align.END,
        orientation: Gtk.Orientation.HORIZONTAL,
        spacing: ACTION_SPACING,
    });
    addActions.append(cancelReviewButton);
    addActions.append(applyButton);
    group.add(addActions);
    const reviewStatus = new Gtk.Label({
        label: '',
        selectable: true,
        use_markup: false,
        visible: false,
        wrap: true,
        xalign: 0,
    });
    group.add(reviewStatus);
    return { applyButton, cancelReviewButton, reviewStatus };
}

function createAddGroup(callbacks: AddViewCallbacks): AddGroupView {
    const group = new Adw.PreferencesGroup({
        description: 'Review the verified release before adding this extension.',
        title: 'Repository',
    });
    const url = new Adw.EntryRow({ hexpand: true, title: 'GitHub repository URL' });
    url.connect('changed', callbacks.onUrlChanged);
    url.set_show_apply_button(false);
    url.set_activates_default(true);
    url.set_input_purpose(Gtk.InputPurpose.URL);
    const urlMessage = new Gtk.Label({
        label: '',
        use_markup: false,
        visible: false,
        wrap: true,
        xalign: 0,
    });
    group.add(url);
    group.add(urlMessage);
    const preview = createPreviewControls(group, callbacks);
    const text = createReviewText();
    group.add(text.reviewLabel);
    group.add(text.reviewTechnical);
    const choices = createModeChoices(callbacks);
    group.add(choices.notifyRow);
    group.add(choices.autoRow);
    const actions = createReviewControls(group, callbacks);
    return {
        addCancelButton: preview.addCancelButton,
        applyButton: actions.applyButton,
        autoChoice: choices.autoChoice,
        autoRow: choices.autoRow,
        cancelReviewButton: actions.cancelReviewButton,
        group,
        notifyChoice: choices.notifyChoice,
        notifyRow: choices.notifyRow,
        previewButton: preview.previewButton,
        reviewLabel: text.reviewLabel,
        reviewStatus: actions.reviewStatus,
        reviewTechnical: text.reviewTechnical,
        reviewTechnicalText: text.reviewTechnicalText,
        url,
        urlMessage,
    };
}

export function createAddReviewView(callbacks: AddViewCallbacks): AddReviewView {
    const page = new Adw.PreferencesPage({ title: 'Add extension' });
    const content = createAddGroup(callbacks);
    page.add(content.group);
    const toolbarView = new Adw.ToolbarView();
    const headerBar = new Adw.HeaderBar();
    toolbarView.add_top_bar(headerBar);
    toolbarView.set_content(page);
    const navigationPage = new Adw.NavigationPage({ child: toolbarView, title: 'Add extension' });
    return {
        addCancelButton: content.addCancelButton,
        applyButton: content.applyButton,
        autoChoice: content.autoChoice,
        autoRow: content.autoRow,
        cancelReviewButton: content.cancelReviewButton,
        group: content.group,
        headerBar,
        navigationPage,
        notifyChoice: content.notifyChoice,
        notifyRow: content.notifyRow,
        page,
        previewButton: content.previewButton,
        reviewLabel: content.reviewLabel,
        reviewStatus: content.reviewStatus,
        reviewTechnical: content.reviewTechnical,
        reviewTechnicalText: content.reviewTechnicalText,
        toolbarView,
        url: content.url,
        urlMessage: content.urlMessage,
    };
}
