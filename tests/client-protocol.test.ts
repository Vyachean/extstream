import assert from 'node:assert/strict';
import { test } from 'node:test';
import { boundedText, parseJson, unicodePointLength } from '../companion/client-json.js';
import {
    isReviewedInstall,
    isReviewedSourceAction,
    validateInstallResult,
    validatePreview,
    validateSourceActionPreview,
    validateSourceActionResult,
} from '../companion/client-review.js';
import { validateResponse } from '../companion/client-views.js';

const previewValue = {
    asset_id: '43',
    asset_name: 'project.zip',
    available_modes: ['notify', 'auto'],
    digest: `sha256:${'a'.repeat(64)}`,
    display_name: 'Project',
    existing_mode: null,
    format: 'extstream-companion-install-preview',
    gnome_major: 51,
    owner_id: '9223372036854775809',
    registered_only: false,
    release_id: '42',
    release_tag: 'v1.2.3',
    repository_id: '18446744073709551615',
    repository_url: 'https://github.com/example/project',
    uuid: 'project@example.org',
    version: 1,
};
const actionValue = {
    action: 'notify',
    asset_id: '43',
    current_mode: 'auto',
    digest: `sha256:${'a'.repeat(64)}`,
    format: 'extstream-companion-source-action-preview',
    has_previous: true,
    owner_id: '9223372036854775809',
    pending: false,
    release_id: '42',
    release_tag: 'v1.2.3',
    repository_id: '18446744073709551615',
    repository_url: 'https://github.com/example/project',
    restrictions: [],
    state_binding: `sha256:${'b'.repeat(64)}`,
    uuid: 'project@example.org',
    verified_baseline: true,
    version: 1,
    warning: '',
};

function invalidPreview(): object {
    const value = structuredClone(previewValue);
    value.asset_id = '18446744073709551616';
    return value;
}
function invalidAction(): object {
    const value: Record<string, unknown> = structuredClone(actionValue);
    value['extra'] = true;
    return value;
}

await test('JSON parser rejects duplicate keys and malformed input', () => {
    assert.throws(() => parseJson('{"a":1,"a":2}'), /duplicate JSON fields/u);
    assert.throws(() => parseJson('{"a":'), /malformed JSON/u);
});

await test('read response validates unknown and missing rows', () => {
    assert.throws(
        () => validateResponse('{"format":"extstream-companion-sources","version":1}', 'sources'),
        /unsupported/u,
    );
    assert.throws(
        () =>
            validateResponse(
                '{"format":"extstream-companion-sources","version":1,"sources":[{"uuid":"bad"}]}',
                'sources',
            ),
        /invalid source row/u,
    );
    const sourceRows = validateResponse(
        '{"format":"extstream-companion-sources","version":1,"sources":[{"uuid":"project@example.org","url":"https://github.com/example/project","mode":"notify","state":"installed","installed_version":null,"available_version":null,"extra_field":"preserved","__proto__":{"polluted":true}}]}',
        'sources',
    );
    const tolerantRows = sourceRows;
    const [tolerantRow] = tolerantRows;
    if (tolerantRow === undefined) {
        throw new Error('validated source row is missing');
    }
    assert.equal(tolerantRow['extra_field'], 'preserved');
    assert.equal(Object.hasOwn(tolerantRow, '__proto__'), true);
    assert.equal(Object.getPrototypeOf(tolerantRow), Object.prototype);
    const pendingRows = validateResponse(
        '{"format":"extstream-companion-pending","version":1,"pending":[{"uuid":"project@example.org","version":"2"}]}',
        'pending',
    );
    assert.deepEqual(pendingRows, [{ uuid: 'project@example.org', version: '2' }]);
    assert.throws(
        () =>
            validateResponse(
                '{"format":"extstream-companion-sources","version":1,"sources":[{"uuid":"project@example.org"}]}',
                'sources',
            ),
        /invalid source row/u,
    );
    assert.throws(
        () =>
            validateResponse(
                '{"format":"extstream-companion-sources","version":1,"sources":[' +
                    '{"uuid":"project@example.org","url":"https://github.com/example/project","mode":"notify","state":"installed","installed_version":null,"available_version":null},' +
                    '{"uuid":"project@example.org","url":"https://github.com/example/project","mode":"notify","state":"installed","installed_version":null,"available_version":null}]}',
                'sources',
            ),
        /invalid or duplicate UUID/u,
    );
});

await test('bounded protocol text cleans controls and truncates by code point', () => {
    const text = boundedText(`${'😀'.repeat(80)}\n`);
    assert.equal(text, `${'😀'.repeat(79)}…`);
    assert.equal(unicodePointLength(text), 80);
    assert.equal(boundedText(null), null);
});

await test('reviewed install preserves u64 decimal IDs and binds exact result', () => {
    const preview = validatePreview(JSON.stringify(previewValue), previewValue.repository_url);
    assert.equal(preview.repository_id, '18446744073709551615');
    assert.equal(isReviewedInstall(preview), true);
    assert.equal(isReviewedInstall(structuredClone(preview)), false);
    assert.equal(Object.isFrozen(preview.available_modes), true);
    assert.throws(
        () =>
            validateInstallResult(
                JSON.stringify({
                    format: 'extstream-companion-install-result',
                    installed_tag: 'different',
                    mode: 'notify',
                    uuid: preview.uuid,
                    version: 1,
                }),
                preview,
                'notify',
            ),
        /mismatched install result/u,
    );
    assert.throws(
        () => validatePreview(JSON.stringify(invalidPreview()), previewValue.repository_url),
        /invalid install preview/u,
    );
});

await test('reviewed source action preserves immutable identity and binds result', () => {
    const preview = validateSourceActionPreview(
        JSON.stringify(actionValue),
        actionValue.uuid,
        'notify',
    );
    assert.equal(isReviewedSourceAction(preview), true);
    assert.equal(isReviewedSourceAction(structuredClone(preview)), false);
    assert.equal(Object.isFrozen(preview.restrictions), true);
    assert.throws(
        () =>
            validateSourceActionResult(
                JSON.stringify({
                    action: 'notify',
                    format: 'extstream-companion-source-action-result',
                    uuid: 'other@example.org',
                    version: 1,
                }),
                preview,
            ),
        /mismatched source action result/u,
    );
    assert.throws(
        () =>
            validateSourceActionPreview(
                JSON.stringify(invalidAction()),
                actionValue.uuid,
                'notify',
            ),
        /preview schema/u,
    );
});
