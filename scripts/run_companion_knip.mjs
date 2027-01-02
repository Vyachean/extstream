import assert from 'node:assert/strict';
import { cp, lstat, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { expectedOutputs } from './companion-typescript-map.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const generated = new Set(expectedOutputs.map((name) => path.join('companion', name)));
const excludedRootDirectories = new Set([
    '.git',
    '.pytest_cache',
    '.companion-test-build',
    'node_modules',
    'target',
]);

function shouldCopy(source) {
    const relative = path.relative(root, source);
    if (relative === '') {
        return true;
    }
    const parts = relative.split(path.sep);
    if (excludedRootDirectories.has(parts[0]) || parts.includes('__pycache__')) {
        return false;
    }
    return !generated.has(relative);
}

async function runKnip(cwd) {
    const result = spawnSync(
        process.execPath,
        [
            path.join(root, 'node_modules/knip/bin/knip.js'),
            '--include',
            'files,dependencies,exports,types',
            '--no-progress',
        ],
        { cwd, encoding: 'utf8' },
    );
    if (result.stdout) process.stdout.write(result.stdout);
    if (result.stderr) process.stderr.write(result.stderr);
    return result;
}

const mirror = await mkdtemp(path.join(os.tmpdir(), 'extstream-knip-mirror-'));
try {
    await cp(root, mirror, { recursive: true, filter: shouldCopy, verbatimSymlinks: true });
    await symlink(path.join(root, 'node_modules'), path.join(mirror, 'node_modules'), 'dir');

    for (const output of expectedOutputs) {
        await assert.rejects(lstat(path.join(mirror, 'companion', output)));
    }
    await lstat(path.join(mirror, 'companion/test-client.js'));
    for (const driver of [
        'scripts/gnome-packaged-driver.js',
        'scripts/gnome-companion-installed-client.js',
        'scripts/gnome-companion-source-scenario.js',
    ]) {
        await lstat(path.join(mirror, driver));
    }

    if (process.argv.includes('--verify-false-negative')) {
        const originalInputs = new Map();
        for (const [file, marker] of [
            ['client-io.ts', 'MirrorProbeClientIo'],
            ['extension.ts', 'MirrorProbeExtension'],
        ]) {
            originalInputs.set(file, await readFile(path.join(root, 'companion', file)));
            await writeFile(
                path.join(mirror, 'companion', file),
                `\nexport function ${marker}(): void {}\nexport type ${marker}Type = { unused: true };\n`,
                { flag: 'a' },
            );
        }
        const result = await runKnip(mirror);
        const output = `${result.stdout}${result.stderr}`;
        assert.equal(result.status, 1, `expected probe diagnostics, got ${result.status}`);
        for (const marker of [
            'MirrorProbeClientIo',
            'MirrorProbeClientIoType',
            'MirrorProbeExtension',
            'MirrorProbeExtensionType',
        ]) {
            assert.match(output, new RegExp(marker, 'u'));
        }
        assert.equal([...output.matchAll(/MirrorProbeClientIo/gu)].length, 2);
        assert.equal([...output.matchAll(/MirrorProbeExtension/gu)].length, 2);
        for (const [file, bytes] of originalInputs) {
            assert.deepEqual(await readFile(path.join(root, 'companion', file)), bytes);
        }
    } else {
        const result = await runKnip(mirror);
        if (result.status !== 0) process.exitCode = result.status ?? 1;
    }
} finally {
    await rm(mirror, { recursive: true, force: true });
}
