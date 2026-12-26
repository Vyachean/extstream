export function sourceTitle(row) {
    if (typeof row.display_name === 'string' && row.display_name.length > 0)
        return row.display_name;
    const local = row.uuid.split('@', 1)[0];
    return local || row.uuid;
}

function boundedText(value) {
    if (value === null || value === undefined) return null;
    const text = String(value).replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ');
    return [...text].length > 80 ? `${[...text].slice(0, 79).join('')}…` : text;
}

export function sourceSummary(row) {
    const mode = row.mode === 'auto' ? 'Automatic updates' : 'Notify me';
    if (row.state === 'pending')
        return `Update ready · ${boundedText(row.available_version) ?? 'version unavailable'}${row.mode === 'auto' ? ' · restart may be needed' : ' · restart to apply'}`;
    if (row.state === 'conflict') return `Needs attention · ${mode}`;
    if (row.state === 'registered') return `Registered · ${mode}`;
    if (row.state === 'unknown') return `Status unavailable · ${mode}`;
    if (row.installed_version !== null) return `${boundedText(row.installed_version)} · ${mode}`;
    return `Installed · ${mode}`;
}

export function sourceTechnicalDetails(row) {
    return `UUID: ${row.uuid}\nRepository: ${row.url}\nInstalled version: ${boundedText(row.installed_version) ?? 'Unknown'}\nAvailable version: ${boundedText(row.available_version) ?? 'None recorded'}\nState: ${row.state}`;
}
