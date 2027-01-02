import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import test from 'node:test';

const root = path.resolve(import.meta.dirname, '../..');

async function runOxlint(source: string): Promise<{ status: number | null; output: string }> {
    const file = path.join(root, 'tests', `.typescript-policy-${process.pid}.ts`);
    try {
        await writeFile(file, source);
        const result = spawnSync(
            process.execPath,
            [
                path.join(root, 'node_modules/oxlint/bin/oxlint'),
                '--config',
                path.join(root, '.oxlintrc.json'),
                '--type-aware',
                '--max-warnings=0',
                '--report-unused-disable-directives-severity',
                'error',
                file,
            ],
            { cwd: root, encoding: 'utf8' },
        );
        const policy = spawnSync(
            process.execPath,
            [path.join(root, 'scripts/check_typescript_policy.mjs'), file],
            { cwd: root, encoding: 'utf8' },
        );
        return {
            output: `${result.stdout}${result.stderr}${policy.stdout}${policy.stderr}`,
            status: result.status === 0 ? policy.status : result.status,
        };
    } finally {
        await rm(file, { force: true });
    }
}

async function runPolicy(source: string): Promise<{ status: number | null; output: string }> {
    const directory = await mkdtemp(path.join(tmpdir(), 'extstream-ts-policy-'));
    const file = path.join(directory, 'fixture.ts');
    try {
        await writeFile(file, source);
        const result = spawnSync(
            process.execPath,
            [path.join(root, 'scripts/check_typescript_policy.mjs'), file],
            { cwd: root, encoding: 'utf8' },
        );
        return { output: `${result.stdout}${result.stderr}`, status: result.status };
    } finally {
        await rm(directory, { force: true, recursive: true });
    }
}

await test('Oxlint accepts const assertions, aliases, annotations, narrowing and exhaustive switches', async () => {
    const result = await runOxlint(`
        import { value as renamed } from './external.js';
        const fixed = { mode: 'ready' } as const;
        const text: unknown = renamed;
        if (typeof text === 'string') { text.toUpperCase(); }
        type State = 'ready' | 'done';
        function render(state: State): string {
            switch (state) {
                case 'ready': { return 'ready'; }
                case 'done': { return 'done'; }
                default: { const impossible: never = state; return impossible; }
            }
        }
        const selected = [fixed, render].at(0);
        if (selected === undefined) { throw new Error('missing fixture value'); }
    `);
    assert.equal(result.status, 0, result.output);
});

await test('Oxlint rejects arbitrary, double, angle and non-null assertions', async () => {
    const result = await runOxlint(`
        const a = value as string;
        const b = value as unknown as string;
        const c = <string>value;
        declare const maybe: string | undefined;
        const d = maybe!;
        void [a, b, c, d];
    `);
    assert.notEqual(result.status, 0);
    assert.match(result.output, /type assertion|assertion/u);
});

await test('Oxlint rejects missing union cases despite a default branch', async () => {
    const result = await runOxlint(`
        type State = 'ready' | 'done';
        function render(state: State): string {
            switch (state) {
                case 'ready': return 'ready';
                default: return 'fallback';
            }
        }
        void render;
    `);
    assert.notEqual(result.status, 0);
    assert.match(result.output, /done|switch/iu);
});

await test('suppression policy rejects missing or empty Oxlint reasons and accepts a meaningful one', async () => {
    const missing = await runPolicy('// oxlint-disable-next-line eslint/no-void\nvoid 1;');
    assert.notEqual(missing.status, 0);
    const empty = await runPolicy('// oxlint-disable-next-line eslint/no-void --   \nvoid 1;');
    assert.notEqual(empty.status, 0);
    const reasoned = await runPolicy(
        '// oxlint-disable-next-line eslint/no-void -- intentional handled promise\nvoid 1;',
    );
    assert.equal(reasoned.status, 0, reasoned.output);
});

await test('Oxlint accepts used reasoned directives and rejects missing reasons and unused directives', async () => {
    const accepted = await runOxlint(`
        // oxlint-disable-next-line eslint/no-void -- intentional handled promise
        void Promise.resolve();
    `);
    assert.equal(accepted.status, 0, accepted.output);
    const missingReason = await runOxlint(`
        // oxlint-disable-next-line eslint/no-void
        void Promise.resolve();
    `);
    assert.notEqual(missingReason.status, 0);
    const unused = await runOxlint(`
        // oxlint-disable-next-line eslint/no-void -- intentional handled promise
        const value = 1;
        void value;
    `);
    assert.notEqual(unused.status, 0);
    assert.match(unused.output, /unused|disable/iu);
});

await test('TypeScript requires a reasoned used ts-expect-error and reports unused directives', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'extstream-ts-suppression-'));
    const file = path.join(directory, 'fixture.ts');
    try {
        await writeFile(
            file,
            '// @ts-expect-error -- intentional invalid assignment fixture\nconst bad: string = 1;\n',
        );
        const used = spawnSync(
            process.execPath,
            [
                path.join(root, 'node_modules/typescript/bin/tsc'),
                '--ignoreConfig',
                '--strict',
                '--noEmit',
                file,
            ],
            { encoding: 'utf8' },
        );
        assert.equal(used.status, 0, `${used.stdout}${used.stderr}`);
        await writeFile(
            file,
            '// @ts-expect-error -- intentional invalid assignment fixture\nconst good: string = "ok";\n',
        );
        const unused = spawnSync(
            process.execPath,
            [
                path.join(root, 'node_modules/typescript/bin/tsc'),
                '--ignoreConfig',
                '--strict',
                '--noEmit',
                file,
            ],
            { encoding: 'utf8' },
        );
        assert.notEqual(unused.status, 0);
        assert.match(`${unused.stdout}${unused.stderr}`, /Unused '@ts-expect-error' directive/u);
    } finally {
        await rm(directory, { force: true, recursive: true });
    }
});

await test('Oxlint rejects ts-ignore and ts-nocheck', async () => {
    const result = await runOxlint(`
        // @ts-ignore -- prohibited even with a reason
        // @ts-nocheck
        const value: string = 'ok';
        void value;
    `);
    assert.notEqual(result.status, 0);
    assert.match(result.output, /@ts-ignore|@ts-nocheck|directive/u);
});
