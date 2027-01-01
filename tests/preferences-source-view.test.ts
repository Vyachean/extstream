import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import test from 'node:test';

await test('source details expose the real remove row to the geometry checkpoint', async () => {
    const view = await readFile(
        path.join(process.cwd(), 'companion/preferences-source-view.ts'),
        'utf8',
    );
    const controller = await readFile(
        path.join(process.cwd(), 'companion/preferences-ui.js'),
        'utf8',
    );

    assert.match(view, /readonly detailRemoveRow: Adw\.ActionRow;/u);
    assert.match(
        view,
        /detailDanger,\s*detailNotify,\s*detailNotifyRow,\s*detailRemove,\s*detailRemoveRow,/u,
    );
    assert.match(view, /detailRemoveRow: actions\.detailRemoveRow/u);
    assert.match(controller, /this\._detailRemoveRow = details\.detailRemoveRow;/u);
});
