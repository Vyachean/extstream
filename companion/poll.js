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
