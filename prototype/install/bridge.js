const REPOSITORY = /^([a-z0-9](?:[a-z0-9-]{0,37}[a-z0-9])?)\/([a-z0-9_.-]{1,100})$/;

export function canonicalRepository(value) {
    if (typeof value !== 'string') return null;
    const match = REPOSITORY.exec(value);
    if (!match || match[1].includes('--') || match[2] === '.' || match[2] === '..' ||
        match[2].toLowerCase().endsWith('.git')) return null;
    return `${match[1]}/${match[2]}`;
}

export function installUri(value) {
    const canonical = canonicalRepository(value);
    if (canonical === null) return null;
    const [owner, repository] = canonical.split('/');
    return `extstream://install/${encodeURIComponent(owner)}/${encodeURIComponent(repository)}`;
}
