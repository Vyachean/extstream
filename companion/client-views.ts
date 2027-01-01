import {
    boundedText,
    parseJson,
    record,
    reject,
    unicodePointLength,
    validMode,
    validUrl,
    validUuid,
} from './client-json.js';

const TEXT_LIMIT = 80;

export type SourceState = 'installed' | 'registered' | 'pending' | 'conflict' | 'unknown';
export interface SourceRow extends Record<string, unknown> {
    readonly uuid: string;
    readonly url: string;
    readonly mode: 'notify' | 'auto';
    readonly state: SourceState;
    readonly installed_version: string | null;
    readonly available_version: string | null;
    readonly display_name?: unknown;
}
export interface PendingRow extends Record<string, unknown> {
    readonly uuid: string;
    readonly version: string;
}

function isSourceState(value: unknown): value is SourceState {
    return (
        value === 'installed' ||
        value === 'registered' ||
        value === 'pending' ||
        value === 'conflict' ||
        value === 'unknown'
    );
}

function isSourceRow(value: unknown): value is SourceRow {
    const row = record(value);
    return (
        row !== null &&
        validUuid(row.uuid) &&
        validUrl(row.url) &&
        validMode(row.mode) &&
        (row.installed_version === null || typeof row.installed_version === 'string') &&
        (row.available_version === null || typeof row.available_version === 'string') &&
        isSourceState(row.state)
    );
}

function isPendingRow(value: unknown): value is PendingRow {
    const row = record(value);
    return row !== null && validUuid(row.uuid) && typeof row.version === 'string';
}

export function validateResponse(raw: string, kind: 'sources'): SourceRow[];
export function validateResponse(raw: string, kind: 'pending'): PendingRow[];
export function validateResponse(
    raw: string,
    kind: 'sources' | 'pending',
): SourceRow[] | PendingRow[] {
    const data = record(parseJson(raw));
    const rows = data?.[kind];
    if (
        data === null ||
        data.format !== `extstream-companion-${kind}` ||
        data.version !== 1 ||
        !Array.isArray(rows)
    ) {
        reject('Extstream returned an unsupported companion response.');
    }
    const seen = new Set<string>();
    if (kind === 'sources') {
        const output: SourceRow[] = [];
        for (const item of rows) {
            if (!isSourceRow(item)) {
                reject('Extstream returned an invalid source row.');
            }
            if (seen.has(item.uuid)) {
                reject('Extstream returned an invalid or duplicate UUID.');
            }
            seen.add(item.uuid);
            output.push(item);
        }
        return output;
    }
    const output: PendingRow[] = [];
    for (const item of rows) {
        if (!isPendingRow(item)) {
            reject('Extstream returned an invalid or duplicate UUID.');
        }
        if (seen.has(item.uuid)) {
            reject('Extstream returned an invalid or duplicate UUID.');
        }
        seen.add(item.uuid);
        output.push(item);
    }
    return output;
}

export function sourceTitle(row: SourceRow): string {
    if (
        typeof row.display_name === 'string' &&
        row.display_name.length > 0 &&
        unicodePointLength(row.display_name) <= TEXT_LIMIT &&
        /^[\p{L}\p{N} _.+()-]+$/u.test(row.display_name)
    ) {
        return row.display_name;
    }
    const [local] = row.uuid.split('@', 1);
    return local === undefined || local.length === 0 ? row.uuid : local;
}

export function sourceSummary(row: SourceRow): string {
    const mode = row.mode === 'auto' ? 'Automatic updates' : 'Notify me';
    if (row.state === 'pending') {
        return `Update ready · ${boundedText(row.available_version) ?? 'version unavailable'}${row.mode === 'auto' ? ' · restart may be needed' : ' · restart to apply'}`;
    }
    if (row.state === 'conflict') {
        return `Needs attention · ${mode}`;
    }
    if (row.state === 'registered') {
        return `Registered · ${mode}`;
    }
    if (row.state === 'unknown') {
        return `Status unavailable · ${mode}`;
    }
    if (row.installed_version !== null) {
        return `${boundedText(row.installed_version)} · ${mode}`;
    }
    return `Installed · ${mode}`;
}

export function sourceTechnicalDetails(row: SourceRow): string {
    return [
        `UUID: ${row.uuid}`,
        `Repository: ${row.url}`,
        `Mode: ${row.mode === 'auto' ? 'Automatic updates' : 'Notify me'}`,
        `Installed version: ${boundedText(row.installed_version) ?? 'Unknown'}`,
        `Available version: ${boundedText(row.available_version) ?? 'None recorded'}`,
        `State: ${row.state}`,
    ].join('\n');
}
