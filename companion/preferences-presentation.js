const SOURCE_ACTION_LABEL = {
    auto: 'Apply automatically',
    notify: 'Notify me',
    remove: 'Stop tracking',
};
const SOURCE_ACTION_EFFECT = {
    auto: 'Automatic mode lets future compatible verified releases be delivered without prompts.',
    notify: 'Notify mode asks for your approval before future deliveries. Pending or installed content is not changed.',
    remove: 'Stop tracking this source only. Installed extension files and settings are kept.',
};
const SOURCE_ACTION_DONE = {
    auto: 'Automatic mode set',
    notify: 'Notify mode set',
    remove: 'Tracking stopped; installed files kept',
};
export const plain = String;
export function errorMessage(value) {
    if ((typeof value === 'object' && value !== null) || typeof value === 'function') {
        const message = 'message' in value ? value.message : undefined;
        return plain(message ?? value);
    }
    return plain(value);
}
export function normalizeUrl(value) {
    const input = value.trim();
    const match = /^https:\/\/github\.com\/(?<owner>[^/?#]+)\/(?<repository>[^/?#]+)\/?$/iu.exec(input);
    const owner = match?.groups?.['owner'];
    const repository = match?.groups?.['repository'];
    if (owner === undefined || repository === undefined) {
        throw new Error('Enter a GitHub repository URL such as https://github.com/owner/repository.');
    }
    return `https://github.com/${owner.toLowerCase()}/${repository.toLowerCase()}`;
}
export function sourceSnapshot(row) {
    return JSON.stringify([
        row.url,
        row.mode,
        row.installed_version,
        row.available_version,
        row.state,
    ]);
}
export function sourceActionLabel(action) {
    return SOURCE_ACTION_LABEL[action];
}
export function sourceActionEffect(action) {
    return SOURCE_ACTION_EFFECT[action];
}
export function sourceActionDone(action) {
    return SOURCE_ACTION_DONE[action];
}
function flag(value) {
    return value ? 'yes' : 'no';
}
export function sourceActionDetails(preview) {
    const restrictions = preview.restrictions.length === 0
        ? 'none'
        : preview.restrictions.map((item) => `- ${plain(item)}`).join('\n');
    return [
        `Action: ${SOURCE_ACTION_LABEL[preview.action]}`,
        `UUID: ${preview.uuid}`,
        `Repository URL: ${preview.repository_url}`,
        `Repository ID: ${preview.repository_id}`,
        `Owner ID: ${preview.owner_id}`,
        `Accepted release: ${preview.release_tag} (ID ${preview.release_id})`,
        `Asset ID: ${preview.asset_id}`,
        `Published digest: ${preview.digest}`,
        `Current mode: ${preview.current_mode}`,
        `Pending delivery: ${flag(preview.pending)}`,
        `Previous tree recorded: ${flag(preview.has_previous)}`,
        `Verified installed baseline: ${flag(preview.verified_baseline)}`,
        `Restrictions: ${restrictions}`,
        preview.warning.length > 0 ? `Warning: ${preview.warning}` : '',
    ]
        .filter(Boolean)
        .join('\n');
}
export function installPreviewDetails(preview) {
    return [
        `UUID: ${preview.uuid}`,
        `Repository URL: ${preview.repository_url}`,
        `Repository ID: ${preview.repository_id}`,
        `Owner ID: ${preview.owner_id}`,
        `Release tag: ${preview.release_tag}`,
        `Release ID: ${preview.release_id}`,
        `Asset: ${preview.asset_name}`,
        `Asset ID: ${preview.asset_id}`,
        `Published digest: ${preview.digest}`,
        `GNOME major: ${preview.gnome_major}`,
    ].join('\n');
}
export function restrictionSummary(restrictions) {
    return restrictions
        .map((reason) => {
        if (reason === 'pending delivery blocks automatic mode' ||
            reason === 'pending delivery blocks source removal') {
            return 'Pending delivery must finish before this change can be made.';
        }
        if (reason === 'recorded previous tree blocks source removal') {
            return 'A recorded previous extension tree must be resolved before tracking can stop.';
        }
        if (reason === 'automatic mode requires a verified installed baseline') {
            return 'A verified installed baseline is required before automatic delivery can be enabled.';
        }
        return `This change is blocked: ${plain(reason)}.`;
    })
        .join('\n');
}
