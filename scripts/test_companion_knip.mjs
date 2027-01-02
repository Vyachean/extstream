import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const knip = path.join(root, 'node_modules/knip/bin/knip.js');
const fixture = await mkdtemp(path.join(os.tmpdir(), 'extstream-knip-'));

try {
    await mkdir(path.join(fixture, 'src'));
    await mkdir(path.join(fixture, '.companion-build'));
    await writeFile(
        path.join(fixture, 'package.json'),
        JSON.stringify({
            name: 'extstream-knip-fixture',
            private: true,
            devDependencies: { 'unused-fixture-dependency': '1.0.0' },
        }),
    );
    await writeFile(
        path.join(fixture, 'knip.json'),
        JSON.stringify({
            entry: ['src/native-entry.ts', 'src/native-driver.js'],
            project: ['src/**/*.ts'],
            includeEntryExports: true,
            tags: ['-gjsentry'],
            paths: {
                __CANONICAL_CLIENT_URI__: ['./src/library.ts'],
            },
        }),
    );
    await writeFile(
        path.join(fixture, 'tsconfig.json'),
        JSON.stringify({ compilerOptions: { rootDir: 'src', outDir: '.companion-build' } }),
    );
    await writeFile(
        path.join(fixture, 'src/native-entry.ts'),
        "import { usedByNativeEntry } from '../.companion-build/library.js';\nusedByNativeEntry();\n/** @gjsentry */ export default class NativeEntry {}\nexport function deadEntryExport(): void {}\n",
    );
    await writeFile(
        path.join(fixture, 'src/native-driver.js'),
        "import { usedByCanonicalDriver } from '__CANONICAL_CLIENT_URI__';\nusedByCanonicalDriver();\n",
    );
    await writeFile(
        path.join(fixture, 'src/library.ts'),
        [
            'export function usedByNativeEntry(): void {}',
            'export function usedByCanonicalDriver(): void {}',
            'export function deadExportedFunction(): void {}',
            'export type DeadExportedType = { unused: true };',
            '',
        ].join('\n'),
    );
    await writeFile(
        path.join(fixture, '.companion-build/library.js'),
        'export function usedByNativeEntry() {}\nexport function usedByCanonicalDriver() {}\nexport function deadExportedFunction() {}\n',
    );

    const result = spawnSync(
        process.execPath,
        [
            knip,
            '--tsConfig',
            'tsconfig.json',
            '--include',
            'files,dependencies,exports,types',
            '--no-progress',
        ],
        {
            cwd: fixture,
            encoding: 'utf8',
        },
    );
    const output = `${result.stdout}${result.stderr}`;
    assert.equal(
        result.status,
        1,
        `expected dead-code diagnostics, received status ${result.status}:\n${output}`,
    );
    assert.match(output, /deadExportedFunction/u);
    assert.match(output, /DeadExportedType/u);
    assert.match(output, /unused-fixture-dependency/u);
    assert.equal([...output.matchAll(/deadExportedFunction/gu)].length, 1);
    assert.equal([...output.matchAll(/DeadExportedType/gu)].length, 1);
    assert.doesNotMatch(output, /usedByNativeEntry/u);
    assert.match(output, /deadEntryExport/u);
    assert.doesNotMatch(output, /NativeEntry/u);
    assert.match(
        await readFile(path.join(fixture, '.companion-build/library.js'), 'utf8'),
        /deadExportedFunction/u,
    );
} finally {
    await rm(fixture, { recursive: true, force: true });
}
