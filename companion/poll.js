// Return only pending entries backed by an exact source observation and a
// recognized Shell extension that has not already received a native update.
export function eligibleNotifications(pending, sources, lookup) {
    const known = new Map(sources.map(row => [row.uuid, row]));
    return pending.filter(item => {
        const source = known.get(item.uuid);
        if (!source || source.state !== 'pending' || source.available_version !== item.version)
            return false;
        const extension = lookup(item.uuid);
        return Boolean(extension && !extension.hasUpdate);
    });
}

export function shouldReportPollError(reportedErrors, error) {
    const reason = String(error?.message ?? error).replace(/\s+/g, ' ').trim().slice(0, 4096);
    if (reportedErrors.has(reason)) return false;
    reportedErrors.add(reason);
    if (reportedErrors.size > 32) reportedErrors.delete(reportedErrors.values().next().value);
    return true;
}
