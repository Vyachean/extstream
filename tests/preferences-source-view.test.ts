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
        path.join(process.cwd(), 'companion/preferences-ui.ts'),
        'utf8',
    );
    const nativeDriver = await readFile(
        path.join(process.cwd(), 'scripts/gnome-packaged-driver.js'),
        'utf8',
    );
    const adapter = await readFile(path.join(process.cwd(), 'companion/prefs.ts'), 'utf8');
    const standalone = await readFile(
        path.join(process.cwd(), 'companion/install-link-app.ts'),
        'utf8',
    );

    assert.match(view, /readonly detailRemoveRow: Adw\.ActionRow;/u);
    assert.match(
        view,
        /detailDanger,\s*detailNotify,\s*detailNotifyRow,\s*detailRemove,\s*detailRemoveRow,/u,
    );
    assert.match(view, /detailRemoveRow: actions\.detailRemoveRow/u);
    assert.match(controller, /this\.sourceDetailsView = composition\.sourceDetailsView;/u);
    assert.match(
        nativeDriver,
        /detail_actions:[\s\S]*?remove:\s*\{mapped:\s*production\.sourceDetailsView\.detailRemoveRow\.get_mapped\(\)/u,
    );
    assert.match(
        nativeDriver,
        /case 'notify':\s*return production\.sourceDetailsView\.detailNotify;/u,
    );
    assert.match(nativeDriver, /case 'auto':\s*return production\.sourceDetailsView\.detailAuto;/u);
    assert.match(
        nativeDriver,
        /case 'remove':\s*return production\.sourceDetailsView\.detailRemove;/u,
    );
    const detailActionEmissions = nativeDriver.match(
        /detailActionButton\(action\)\.emit\('clicked'\)/gu,
    );
    assert.equal(detailActionEmissions?.length, 2);

    assert.match(adapter, /new ExtstreamPreferencesUI\(window, \(\) => this\.ui === ui\)/u);
    assert.match(adapter, /this\.ui = ui;\s*ui\.start\(\);/u);
    assert.match(
        nativeDriver,
        /async fillPreferencesWindow\(window\)[\s\S]*?await adapter\.fillPreferencesWindow\(window\);\s*production = adapter\.ui;/u,
    );
    assert.match(standalone, /new ExtstreamPreferencesUI\(window\);\s*preferences\.start\(\);/u);

    const computedLegacyAccess = ['production[`_detail$', '{action}`]'].join('');
    const noComputedProductionAccess = /production\s*\[/u;
    assert.match(computedLegacyAccess, noComputedProductionAccess);
    assert.doesNotMatch(nativeDriver, noComputedProductionAccess);
});
