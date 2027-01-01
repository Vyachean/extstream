import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
    appendFile,
    copyFile,
    cp,
    mkdtemp,
    rm,
    symlink,
    unlink,
    writeFile,
} from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

// The npm scripts run from the repository root, so the working directory is the source root.
const repositoryRoot = process.cwd();
const checker = path.join(repositoryRoot, 'scripts', 'check_companion_typescript.mjs');

interface Fixture {
    readonly companion: string;
    readonly root: string;
}

async function createFixture(): Promise<Fixture> {
    const root = await mkdtemp(path.join(tmpdir(), 'extstream-companion-drift-'));
    const companion = path.join(root, 'companion');
    await cp(path.join(repositoryRoot, 'companion'), companion, { recursive: true });
    await copyFile(path.join(repositoryRoot, 'tsconfig.json'), path.join(root, 'tsconfig.json'));
    await symlink(
        path.join(repositoryRoot, 'node_modules'),
        path.join(root, 'node_modules'),
        'dir',
    );
    return { companion, root };
}

function runChecker(root: string): { readonly status: number | null; readonly stderr: string } {
    const result = spawnSync(process.execPath, [checker, root], { encoding: 'utf8' });
    return { status: result.status, stderr: result.stderr };
}

async function withFixture(run: (fixture: Fixture) => Promise<void>): Promise<void> {
    const fixture = await createFixture();
    try {
        await run(fixture);
    } finally {
        await rm(fixture.root, { force: true, recursive: true });
    }
}

await test('clean sources reproduce the checked-in generated outputs', async () => {
    const fixture = await createFixture();
    try {
        const result = runChecker(fixture.root);
        assert.equal(result.status, 0, result.stderr);
    } finally {
        await rm(fixture.root, { force: true, recursive: true });
    }
});

await test('edited generated output is rejected', async () => {
    await withFixture(async ({ companion, root }) => {
        await appendFile(path.join(companion, 'poll.js'), '\n// stale edit\n');
        const result = runChecker(root);
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /companion\/poll\.js differs/u);
    });
});

await test('missing generated output is rejected', async () => {
    await withFixture(async ({ companion, root }) => {
        await unlink(path.join(companion, 'config.js'));
        const result = runChecker(root);
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /missing generated companion\/config\.js/u);
    });
});

await test('extra TypeScript source is rejected', async () => {
    await withFixture(async ({ companion, root }) => {
        await writeFile(path.join(companion, 'unexpected.ts'), 'export {};\n');
        const result = runChecker(root);
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /TypeScript sources must be exactly/u);
    });
});

await test('extra generated JavaScript is rejected', async () => {
    await withFixture(async ({ companion, root }) => {
        await writeFile(path.join(companion, 'unexpected.js'), 'export {};\n');
        const result = runChecker(root);
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /companion JavaScript files must be exactly/u);
    });
});
