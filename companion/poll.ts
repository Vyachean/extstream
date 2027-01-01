export interface PendingNotification {
    readonly uuid: string;
    readonly version: string;
}

export interface SourceObservation {
    readonly uuid: string;
    readonly state: string;
    readonly available_version: string | null;
}

export interface ExtensionObservation {
    readonly hasUpdate: boolean;
}

export type ExtensionLookup = (uuid: string) => ExtensionObservation | undefined;

const MAX_ERROR_REASON_LENGTH = 4096;
const MAX_POLL_ERROR_REASONS = 32;
const MAX_NOTIFICATION_ERROR_REASONS_PER_UUID = 8;

// Return only pending entries backed by an exact source observation.
// The recognized Shell extension must not already have received a native update.
export function eligibleNotifications<T extends PendingNotification>(
    pending: readonly T[],
    sources: readonly SourceObservation[],
    lookup: ExtensionLookup,
): T[] {
    const known = new Map(sources.map((row) => [row.uuid, row]));
    return pending.filter((item) => {
        const source = known.get(item.uuid);
        if (
            source === undefined ||
            source.state !== 'pending' ||
            source.available_version !== item.version
        ) {
            return false;
        }
        const extension = lookup(item.uuid);
        return extension !== undefined && !extension.hasUpdate;
    });
}

// Only primitives have meaningful diagnostic text.
// Other shapes get a fixed label instead of "[object Object]".
function reasonText(value: unknown): string {
    if (typeof value === 'string') {
        return value;
    }
    if (typeof value === 'number' || typeof value === 'boolean' || typeof value === 'bigint') {
        return String(value);
    }
    return 'unknown error';
}

function errorReason(error: unknown): string {
    let raw: string;
    if (error instanceof Error) {
        raw = error.message;
    } else if (typeof error === 'object' && error !== null && 'message' in error) {
        raw = reasonText(error.message);
    } else {
        raw = reasonText(error);
    }
    return raw.replaceAll(/\s+/gu, ' ').trim().slice(0, MAX_ERROR_REASON_LENGTH);
}

export function shouldReportPollError(
    reportedErrors: Set<string>,
    error: unknown,
    operation = 'poll',
): boolean {
    const reason = `${operation}: ${errorReason(error)}`;
    if (reportedErrors.has(reason)) {
        return false;
    }
    reportedErrors.add(reason);
    // Notification entries live only while their UUID remains pending.
    // They are cleared on recovery. Transient read diagnostics are bounded independently.
    if (!operation.startsWith('notify:')) {
        const pollErrors = [...reportedErrors].filter((item) => !item.startsWith('notify:'));
        if (pollErrors.length > MAX_POLL_ERROR_REASONS) {
            const oldest = pollErrors.at(0);
            if (oldest !== undefined) {
                reportedErrors.delete(oldest);
            }
        }
    }
    return true;
}

export function clearPollError(reportedErrors: Set<string>, operation: string): void {
    const prefix = `${operation}: `;
    for (const reason of reportedErrors) {
        if (reason.startsWith(prefix)) {
            reportedErrors.delete(reason);
        }
    }
}

export function shouldReportNotificationError(
    reportedErrors: Set<string>,
    uuid: string,
    error: unknown,
): boolean {
    const operation = `notify:${uuid}`;
    const prefix = `${operation}: `;
    const reason = `${prefix}${errorReason(error)}`;
    if (reportedErrors.has(reason)) {
        return false;
    }
    // Keep a bounded set of distinct causes for each live pending UUID.
    // Never evict another UUID's causes: it may remain pending across many polls.
    let count = 0;
    for (const existing of reportedErrors) {
        if (existing.startsWith(prefix)) {
            count += 1;
        }
    }
    if (count >= MAX_NOTIFICATION_ERROR_REASONS_PER_UUID) {
        return false;
    }
    reportedErrors.add(reason);
    return true;
}

export function clearNotificationError(reportedErrors: Set<string>, uuid: string): void {
    clearPollError(reportedErrors, `notify:${uuid}`);
}

export function clearResolvedNotificationErrors(
    reportedErrors: Set<string>,
    pendingUuids: ReadonlySet<string>,
): void {
    for (const operationKey of reportedErrors) {
        if (!operationKey.startsWith('notify:')) {
            continue;
        }
        const uuidStart = 'notify:'.length;
        const separator = operationKey.indexOf(': ', uuidStart);
        if (separator < uuidStart) {
            continue;
        }
        const uuid = operationKey.slice(uuidStart, separator);
        if (!pendingUuids.has(uuid)) {
            reportedErrors.delete(operationKey);
        }
    }
}
