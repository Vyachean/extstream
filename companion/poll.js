// Return only pending entries backed by an exact source observation and a
// recognized Shell extension that has not already received a native update.
export function eligibleNotifications(pending, sources, lookup) {
    const known = new Map(sources.map((row) => [row.uuid, row]));
    return pending.filter((item) => {
        const source = known.get(item.uuid);
        if (!source || source.state !== 'pending' || source.available_version !== item.version) {
            return false;
        }
        const extension = lookup(item.uuid);
        return Boolean(extension && !extension.hasUpdate);
    });
}
function errorReason(error) {
    let raw;
    if (error instanceof Error) {
        raw = error.message;
    }
    else if (typeof error === 'object' && error !== null && 'message' in error) {
        raw = String(error.message ?? error);
    }
    else {
        raw = String(error);
    }
    return raw.replace(/\s+/g, ' ').trim().slice(0, 4096);
}
export function shouldReportPollError(reportedErrors, error, operation = 'poll') {
    const reason = `${operation}: ${errorReason(error)}`;
    if (reportedErrors.has(reason))
        return false;
    reportedErrors.add(reason);
    // Notification entries live only while their UUID remains pending and are cleared
    // on recovery. Bound transient read diagnostics independently of that item set.
    if (!operation.startsWith('notify:')) {
        const pollErrors = [...reportedErrors].filter((item) => !item.startsWith('notify:'));
        if (pollErrors.length > 32) {
            const oldest = pollErrors.at(0);
            if (oldest !== undefined)
                reportedErrors.delete(oldest);
        }
    }
    return true;
}
export function clearPollError(reportedErrors, operation) {
    const prefix = `${operation}: `;
    for (const reason of reportedErrors) {
        if (reason.startsWith(prefix))
            reportedErrors.delete(reason);
    }
}
export function shouldReportNotificationError(reportedErrors, uuid, error) {
    const operation = `notify:${uuid}`;
    const prefix = `${operation}: `;
    const reason = `${prefix}${errorReason(error)}`;
    if (reportedErrors.has(reason))
        return false;
    // Keep a bounded set of distinct causes for each live pending UUID. Never
    // evict another UUID's causes: it may remain pending across many polls.
    let count = 0;
    for (const existing of reportedErrors)
        if (existing.startsWith(prefix))
            count++;
    if (count >= 8)
        return false;
    reportedErrors.add(reason);
    return true;
}
export function clearNotificationError(reportedErrors, uuid) {
    clearPollError(reportedErrors, `notify:${uuid}`);
}
