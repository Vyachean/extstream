import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import vm from 'node:vm';

const html = await readFile(new URL('../install/index.html', import.meta.url), 'utf8');
const bridge = await readFile(new URL('../install/bridge.js', import.meta.url), 'utf8');
const match = html.match(/<script type="module">([\s\S]*?)<\/script>/);
assert.ok(match, 'install page module is present');
const pageScript = match[1].replace("import {canonicalRepository, installUri} from './bridge.js';", '');
const bridgeScript = bridge.replaceAll('export function ', 'function ');

function render(search) {
    const elements = Object.fromEntries(['status', 'repository', 'open'].map(id => [id, {
        textContent: '', hidden: id !== 'status', href: '',
    }]));
    const context = vm.createContext({
        document: {querySelector: selector => elements[selector.slice(1)]},
        location: {search}, URLSearchParams, canonicalRepository: undefined, installUri: undefined,
    });
    vm.runInContext(`${bridgeScript}\n${pageScript}`, context);
    return elements;
}

const valid = render('?repo=OWNER/Repo.name');
assert.equal(valid.repository.hidden, false);
assert.equal(valid.repository.textContent, 'GitHub repository: owner/repo.name');
assert.equal(valid.open.hidden, false);
assert.equal(valid.open.href, 'extstream://install/github/owner/repo.name');
assert.match(valid.status.textContent, /review before installation/);

for (const query of ['?repo=owner%2F..', '?repo=owner%2Frepo&repo=other%2Fthing', '?repo=owner%2F.repo', '?other=owner%2Frepo']) {
    const invalid = render(query);
    assert.equal(invalid.open.hidden, true, `invalid link became visible: ${query}`);
    assert.equal(invalid.repository.hidden, true, `invalid repository became visible: ${query}`);
    assert.match(invalid.status.textContent, /exactly one valid/);
}
console.log('Extstream install page DOM checks passed.');
