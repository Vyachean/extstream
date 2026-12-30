import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import vm from 'node:vm';

const html = await readFile(new URL('../install/index.html', import.meta.url), 'utf8');
const bridge = await readFile(new URL('../install/bridge.js', import.meta.url), 'utf8');
const corpus = JSON.parse(await readFile(new URL('../install/repository-corpus.json', import.meta.url), 'utf8'));
assert.match(html, /\[hidden\]\s*\{\s*display:\s*none\s*!important\s*\}/, 'hidden elements must stay hidden despite #open styling');
assert.match(html, /installation instructions/, 'invalid links must retain installation instructions');
assert.doesNotMatch(html, /OWNER\/REPOSITORY/, 'the page must not show a placeholder install command');
const match = html.match(/<script type="module">([\s\S]*?)<\/script>/);
assert.ok(match, 'install page module is present');
const pageScript = match[1].replace("import {canonicalRepository, installUri} from './bridge.js';", '');
const bridgeScript = bridge.replaceAll('export function ', 'function ');

function render(search) {
    const elements = Object.fromEntries(['status', 'repository', 'open', 'command-line', 'command'].map(id => [id, {
        textContent: '', hidden: id !== 'status', href: '',
    }]));
    const context = vm.createContext({
        document: {querySelector: selector => elements[selector.slice(1)]},
    location: {search}, URLSearchParams,
    });
    vm.runInContext(`${bridgeScript}\n${pageScript}`, context);
    return elements;
}

const valid = render('?repo=OWNER/Repo.name');
assert.equal(valid.repository.hidden, false);
assert.equal(valid.repository.textContent, 'GitHub repository: owner/repo.name');
assert.equal(valid.open.hidden, false);
assert.equal(valid.open.href, 'extstream://install/github/owner/repo.name');
assert.equal(valid['command-line'].hidden, false);
assert.equal(valid.command.textContent, 'extstream install https://github.com/owner/repo.name');
assert.match(valid.status.textContent, /review before installation/);

for (const {input} of corpus.valid) {
    const rendered = render(`?repo=${encodeURIComponent(input)}`);
    assert.equal(rendered.open.hidden, false, `shared valid corpus link hidden: ${input}`);
    assert.equal(rendered.command.textContent, `extstream install https://github.com/${input.toLowerCase()}`);
}

for (const input of corpus.invalid) {
    const invalid = render(`?repo=${encodeURIComponent(input)}`);
    assert.equal(invalid.open.hidden, true, `invalid corpus link became visible: ${input}`);
    assert.equal(invalid.open.href, '', `invalid corpus link retained an activation target: ${input}`);
    assert.equal(invalid['command-line'].hidden, true, `invalid corpus link exposed command: ${input}`);
    assert.equal(invalid.command.textContent, '', `invalid corpus link exposed command text: ${input}`);
}
for (const query of ['?repo=owner%2F..', '?repo=owner%2Frepo&repo=other%2Fthing', '?repo=owner%2F.repo', '?other=owner%2Frepo', '?repo=owner%2Frepo&extra=1', '?repo=owner%2Frepo&repo=owner%2Frepo']) {
    const invalid = render(query);
    assert.equal(invalid.open.hidden, true, `invalid link became visible: ${query}`);
    assert.equal(invalid.open.href, '', `invalid link retained an activation target: ${query}`);
    assert.equal(invalid['command-line'].hidden, true, `invalid link exposed command: ${query}`);
    assert.equal(invalid.command.textContent, '');
    assert.equal(invalid.repository.hidden, true, `invalid repository became visible: ${query}`);
    assert.match(invalid.status.textContent, /exactly one valid/);
}
console.log('Extstream install page DOM checks passed.');
