import assert from 'node:assert/strict';
import test from 'node:test';
import {
    normalizeUrl,
    installPreviewDetails,
    restrictionSummary,
    sourceActionDetails,
    sourceActionEffect,
    sourceActionLabel,
    sourceSnapshot,
    errorMessage,
} from '../companion/preferences-presentation.js';
import type { InstallPreview, SourceActionPreview } from '../companion/client-review.js';
import type { SourceRow } from '../companion/client-views.js';
import { configuredExecutablePath } from '../companion/config.js';

await test('repository URL normalization and configured error feedback stay stable', () => {
    assert.equal(
        normalizeUrl(' HTTPS://GitHub.com/Vyachean/Extstream/ '),
        'https://github.com/vyachean/extstream',
    );
    for (const input of [
        'http://github.com/a/b',
        'https://github.com/a/b/tree/main',
        'https://github.com/a/b?q=x',
        '',
    ]) {
        assert.throws(() => normalizeUrl(input), /Enter a GitHub repository URL/u);
    }
    assert.equal(configuredExecutablePath(), '');
    assert.equal(errorMessage(new Error('read failed')), 'read failed');
    assert.equal(
        errorMessage({ code: 7, message: 'backend refused request' }),
        'backend refused request',
    );
    assert.equal(errorMessage('unstructured failure'), 'unstructured failure');
    assert.equal(errorMessage({ code: 7 }), '[object Object]');
});

await test('source snapshots retain exact row order and opaque identifiers', () => {
    const row: SourceRow = {
        available_version: null,
        installed_version: 'v 1',
        mode: 'auto',
        state: 'pending',
        url: 'https://github.com/Owner/Repo',
        uuid: 'opaque UUID',
    };
    assert.equal(
        sourceSnapshot(row),
        '["https://github.com/Owner/Repo","auto","v 1",null,"pending"]',
    );
});

await test('source technical and restriction text is stable', () => {
    const preview: SourceActionPreview = {
        action: 'remove',
        asset_id: 'asset opaque',
        current_mode: 'notify',
        digest: 'sha256:abc',
        format: 'extstream-companion-source-action-preview',
        has_previous: false,
        owner_id: 'owner opaque',
        pending: false,
        release_id: 'release opaque',
        release_tag: 'v1',
        repository_id: 'repo opaque',
        repository_url: 'https://github.com/o/r',
        restrictions: ['recorded previous tree blocks source removal'],
        state_binding: 'opaque',
        uuid: 'u',
        verified_baseline: true,
        version: 1,
        warning: 'Review warning',
    };
    assert.equal(
        sourceActionDetails(preview),
        [
            'Action: Stop tracking',
            'UUID: u',
            'Repository URL: https://github.com/o/r',
            'Repository ID: repo opaque',
            'Owner ID: owner opaque',
            'Accepted release: v1 (ID release opaque)',
            'Asset ID: asset opaque',
            'Published digest: sha256:abc',
            'Current mode: notify',
            'Pending delivery: no',
            'Previous tree recorded: no',
            'Verified installed baseline: yes',
            'Restrictions: - recorded previous tree blocks source removal',
            'Warning: Review warning',
        ].join('\n'),
    );
    assert.equal(
        restrictionSummary(preview.restrictions),
        'A recorded previous extension tree must be resolved before tracking can stop.',
    );
    assert.equal(sourceActionLabel('auto'), 'Apply automatically');
    assert.equal(
        sourceActionEffect('notify'),
        'Notify mode asks for your approval before future deliveries. Pending or installed content is not changed.',
    );
});

await test('install technical details keep opaque identities and exact labels', () => {
    const install: InstallPreview = {
        asset_id: 'asset opaque',
        asset_name: 'extension.zip',
        available_modes: ['notify', 'auto'],
        digest: 'sha256:abc',
        display_name: 'Extension Name',
        existing_mode: null,
        format: 'extstream-companion-install-preview',
        gnome_major: 51,
        owner_id: 'owner opaque',
        registered_only: false,
        release_id: 'release opaque',
        release_tag: 'v1',
        repository_id: 'repo opaque',
        repository_url: 'https://github.com/o/r',
        uuid: 'opaque uuid',
        version: 1,
    };
    assert.equal(
        installPreviewDetails(install),
        [
            'UUID: opaque uuid',
            'Repository URL: https://github.com/o/r',
            'Repository ID: repo opaque',
            'Owner ID: owner opaque',
            'Release tag: v1',
            'Release ID: release opaque',
            'Asset: extension.zip',
            'Asset ID: asset opaque',
            'Published digest: sha256:abc',
            'GNOME major: 51',
        ].join('\n'),
    );
});
