const REPOSITORY = /^([a-z0-9](?:[a-z0-9-]{0,37}[a-z0-9])?)\/([a-z0-9][a-z0-9_.-]{0,99})$/i;
export function canonicalRepository(value) {
    if (typeof value !== 'string' || value.length > 140 || /[^\x00-\x7f]/.test(value) || /[\x00-\x20\x7f-\x9f]/.test(value)) return null;
    const match = REPOSITORY.exec(value);
    if (!match || match[1].includes('--') || match[2] === '.' || match[2] === '..' || match[2].toLowerCase().endsWith('.git')) return null;
    return `${match[1].toLowerCase()}/${match[2].toLowerCase()}`;
}
export function installUri(value) {
    const canonical = canonicalRepository(value);
    if (canonical === null) return null;
    const [owner, repository] = canonical.split('/');
    return `extstream://install/github/${owner}/${repository}`;
}
