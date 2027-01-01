import type { SourceAction, SourceActionPreview } from './client-review.js';
import type { SourceRow } from './client-views.js';
import type { OperationKind } from './preferences-operation.js';
import {
    plain,
    restrictionSummary,
    sourceActionDetails,
    sourceActionEffect,
    sourceActionLabel,
} from './preferences-presentation.js';

interface VisibilityPort {
    readonly set_visible: (visible: boolean) => void;
}

interface LabelPort extends VisibilityPort {
    readonly set_label: (label: string) => void;
}

interface ReviewStatusPort extends LabelPort {
    readonly get_label: () => string;
}

interface ActionPort extends LabelPort {
    readonly add_css_class: (name: string) => void;
    readonly remove_css_class: (name: string) => void;
    readonly set_sensitive: (sensitive: boolean) => void;
}

interface ExpanderPort extends VisibilityPort {
    readonly set_expanded: (expanded: boolean) => void;
}

// Narrow port satisfied by the real SourceDetailsView; it never names GTK at runtime.
export interface SourceFlowView {
    readonly detailAuto: ActionPort;
    readonly detailNotify: ActionPort;
    readonly detailRemove: ActionPort;
    readonly sourceCancel: ActionPort;
    readonly sourceConfirm: ActionPort;
    readonly sourceGroup: VisibilityPort;
    readonly sourceReviewLabel: LabelPort;
    readonly sourceReviewStatus: ReviewStatusPort;
    readonly sourceTechnical: ExpanderPort;
    readonly sourceTechnicalText: LabelPort;
}

export interface ReviewControls {
    readonly busy: boolean;
    readonly kind: OperationKind | null;
    readonly listRow: SourceRow | null;
    readonly reviewed: SourceActionPreview | null;
}

// Widget writes only. The owner in preferences-source-flow.ts decides what state changed.

export function renderControls(view: SourceFlowView, controls: ReviewControls): void {
    const statusText = view.sourceReviewStatus.get_label();
    const { reviewed } = controls;
    view.sourceReviewStatus.set_visible(statusText !== '');
    view.sourceGroup.set_visible(
        reviewed !== null || controls.kind === 'source-preview' || statusText !== '',
    );
    view.sourceConfirm.set_visible(reviewed !== null);
    view.sourceCancel.set_visible(reviewed !== null);
    view.sourceConfirm.set_sensitive(
        !controls.busy && reviewed !== null && reviewed.restrictions.length === 0,
    );
    view.sourceCancel.set_sensitive(!controls.busy && reviewed !== null);
    const row = controls.listRow;
    for (const button of [view.detailNotify, view.detailAuto, view.detailRemove]) {
        button.set_sensitive(!controls.busy && row !== null);
    }
    if (row === null) {
        return;
    }
    view.detailNotify.set_label(row.mode === 'notify' ? 'Current' : 'Choose');
    view.detailAuto.set_label(row.mode === 'auto' ? 'Current' : 'Choose');
    view.detailNotify.remove_css_class('suggested-action');
    view.detailAuto.remove_css_class('suggested-action');
    if (row.mode !== 'notify') {
        view.detailNotify.add_css_class('suggested-action');
    }
    if (row.mode !== 'auto') {
        view.detailAuto.add_css_class('suggested-action');
    }
}

export function renderCleared(view: SourceFlowView, message: string): void {
    view.sourceReviewLabel.set_label('');
    view.sourceReviewStatus.set_label(message);
    view.sourceReviewStatus.set_visible(message !== '');
    view.sourceTechnicalText.set_label('');
    view.sourceTechnical.set_visible(false);
    view.sourceTechnical.set_expanded(false);
}

export function renderChecking(view: SourceFlowView, action: SourceAction): void {
    view.sourceReviewLabel.set_label(`Checking ${sourceActionLabel(action)}…`);
    view.sourceReviewStatus.set_label('');
    view.sourceReviewStatus.set_visible(false);
    view.sourceGroup.set_visible(true);
}

export function renderPreview(view: SourceFlowView, previewed: SourceActionPreview): void {
    view.sourceReviewLabel.set_label(sourceActionEffect(previewed.action));
    view.sourceTechnicalText.set_label(sourceActionDetails(previewed));
    view.sourceTechnical.set_visible(true);
    view.sourceConfirm.set_label(
        previewed.action === 'remove' ? 'Stop tracking' : sourceActionLabel(previewed.action),
    );
    view.sourceConfirm.remove_css_class('destructive-action');
    view.sourceConfirm.remove_css_class('suggested-action');
    view.sourceConfirm.add_css_class(
        previewed.action === 'remove' ? 'destructive-action' : 'suggested-action',
    );
    view.sourceTechnical.set_expanded(false);
    view.sourceReviewStatus.set_label(
        previewed.restrictions.length > 0
            ? restrictionSummary(previewed.restrictions)
            : 'Confirm to apply this change.',
    );
    view.sourceReviewStatus.set_visible(true);
}

function errorMessage(error: unknown): unknown {
    const message =
        typeof error === 'object' && error !== null && 'message' in error
            ? error.message
            : undefined;
    return message ?? error;
}

// Exact error copy used by both refused previews and uncertain confirmations.
export function failureDetail(error: unknown): string {
    return plain(errorMessage(error));
}

export function renderMissing(view: SourceFlowView): void {
    view.sourceReviewStatus.set_label(
        'This source is no longer tracked. Refresh sources before reviewing it.',
    );
}

export function renderAlreadyUsing(view: SourceFlowView, action: SourceAction): void {
    view.sourceReviewStatus.set_label(
        `Already using ${sourceActionLabel(action)}. No action is needed.`,
    );
}

export function renderChooseAction(view: SourceFlowView): void {
    view.sourceReviewStatus.set_label('Choose a source action and review it before confirming.');
}

export function renderRestricted(view: SourceFlowView, restrictions: readonly string[]): void {
    view.sourceReviewStatus.set_label(restrictionSummary(restrictions));
}

export function renderInProgress(view: SourceFlowView): void {
    view.sourceReviewStatus.set_label(
        'Source action in progress. Waiting for the result; do not close this window until it finishes.',
    );
}

export function renderPreviewError(view: SourceFlowView, message: string): void {
    view.sourceReviewLabel.set_label('');
    view.sourceReviewStatus.set_label(message);
    view.sourceReviewStatus.set_visible(true);
}
