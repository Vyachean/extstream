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
                '--format=unix',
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

await test('Oxlint rejects each assertion form with its exact rule', async (context) => {
    const cases = [
        [
            'arbitrary assertion',
            'declare const value: unknown; const _result = value as string;',
            1,
        ],
        [
            'double assertion',
            'declare const value: unknown; const _result = value as unknown as string;',
            1,
        ],
        ['angle assertion', 'declare const value: unknown; const _result = <string>value;', 1],
        [
            'non-null assertion',
            'declare const value: string | undefined; const _result = value!;',
            1,
        ],
    ] as const;
    await Promise.all(
        cases.map(([name, source]) =>
            context.test(name, async () => {
                const result = await runOxlint(source);
                assert.notEqual(result.status, 0);
                const rule =
                    name === 'non-null assertion'
                        ? 'no-non-null-assertion'
                        : 'consistent-type-assertions';
                assert.match(result.output, new RegExp(`\\[Error/typescript\\(${rule}\\)\\]`, 'u'));
            }),
        ),
    );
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
    assert.match(result.output, /\[Error\/typescript\(switch-exhaustiveness-check\)\]/u);
});

await test('suppression policy requires explicit rules and meaningful reasons', async (context) => {
    const cases = [
        [
            'missing reason',
            '// oxlint-disable-next-line eslint/no-void\nvoid 1;',
            /meaningful reason/u,
        ],
        [
            'empty reason',
            '// oxlint-disable-next-line eslint/no-void --   \nvoid 1;',
            /meaningful reason/u,
        ],
        [
            'blanket disable',
            '// oxlint-disable -- intentional blanket suppression\nvoid 1;',
            /explicit rule IDs|line- or next-line-scoped/u,
        ],
        [
            'reasoned file-wide rule disable',
            '/* oxlint-disable typescript/consistent-type-assertions -- deliberate reason provided */\nvoid 1;',
            /line- or next-line-scoped/u,
        ],
        [
            'reasoned region rule disable',
            '/* eslint-disable typescript/consistent-type-assertions -- deliberate reason provided */\nvoid 1;\n/* eslint-enable typescript/consistent-type-assertions */',
            /line- or next-line-scoped/u,
        ],
        [
            'policy-critical rule bypass',
            '// oxlint-disable-next-line typescript/ban-ts-comment -- intentional suppression reason\n// @ts-ignore -- this must remain prohibited\nconst value: string = "ok";',
            /policy-critical TypeScript rules/u,
        ],
        [
            'all-rules disable',
            '// eslint-disable * -- intentional blanket suppression\nvoid 1;',
            /explicit rule IDs/u,
        ],
        [
            'meaningful scoped reason',
            '// oxlint-disable-next-line eslint/no-void -- intentional handled promise\nvoid 1;',
            null,
        ],
    ] as const;
    await Promise.all(
        cases.map(([name, source, expected]) =>
            context.test(name, async () => {
                const result = await runPolicy(source);
                if (expected === null) {
                    assert.equal(result.status, 0, result.output);
                } else {
                    assert.equal(result.status, 1);
                    assert.match(result.output, expected);
                }
            }),
        ),
    );
});

await test('parser-backed policy ignores directive lookalikes and finds template interpolation comments', async () => {
    const source = [
        'const text = "// oxlint-disable eslint/no-void";',
        String.raw`const pattern = /\/\/ eslint-disable eslint\/no-void/;`,
        'const template = `// oxlint-disable eslint/no-void`;',
        'const expression = `${(',
        '    // eslint-disable-next-line eslint/no-void',
        '    void Promise.resolve()',
        ')}`;',
        'export { expression };',
    ].join('\n');
    const policy = await runPolicy(source);
    assert.equal(policy.status, 1);
    assert.equal([...policy.output.matchAll(/meaningful reason/gu)].length, 1, policy.output);
    const legacyTemplate = [
        'const expression = `${(',
        '    // oxlint-disable-next-line eslint/no-void -- intentional handled promise',
        '    void Promise.resolve()',
        ')}`;',
        'export { expression };',
    ].join('\n');
    const legacyAlias =
        '// eslint-disable-next-line eslint/no-void -- intentional handled promise\nvoid Promise.resolve();';
    const interpolation = await runOxlint(legacyTemplate);
    assert.equal(interpolation.status, 0, interpolation.output);
    const alias = await runOxlint(legacyAlias);
    assert.equal(alias.status, 0, alias.output);
});

await test('multiline block suppression without a reason is rejected', async () => {
    const result = await runPolicy('/* eslint-disable-next-line eslint/no-void\n */\nvoid 1;');
    assert.equal(result.status, 1);
    assert.match(result.output, /meaningful reason/u);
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
    assert.match(missingReason.output, /meaningful reason|description/u);
    const unused = await runOxlint(`
        // oxlint-disable-next-line eslint/no-void -- intentional handled promise
        export const value = 1;
    `);
    assert.equal(unused.status, 1);
    assert.match(unused.output, /unused.*disable|disable.*unused/isu);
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

await test('policy rejects a reasonless used ts-expect-error with its exact diagnostic', async () => {
    const result = await runPolicy('// @ts-expect-error\nconst bad: string = 1;');
    assert.equal(result.status, 1);
    assert.match(result.output, /@ts-expect-error requires a meaningful reason/u);
    const oxlint = await runOxlint('// @ts-expect-error\nconst bad: string = 1;');
    assert.notEqual(oxlint.status, 0);
    assert.match(oxlint.output, /description.*\[Error\/typescript\(ban-ts-comment\)\]/u);
});

await test('Oxlint rejects ts-ignore and ts-nocheck separately', async (context) => {
    await Promise.all(
        ['@ts-ignore -- prohibited despite reason', '@ts-nocheck'].map((directive) =>
            context.test(directive, async () => {
                const result = await runOxlint(`// ${directive}\nconst value: string = 'ok';`);
                assert.notEqual(result.status, 0);
                assert.match(result.output, /\[Error\/typescript\(ban-ts-comment\)\]/u);
            }),
        ),
    );
});

await test('parser-backed policy independently rejects ts-ignore and ts-nocheck prefixes', async () => {
    const result = await runPolicy(
        '// @ts-ignore -- deliberate reason\n// @ts-nocheck -- deliberate reason',
    );
    assert.equal(result.status, 1);
    assert.equal([...result.output.matchAll(/is prohibited/gu)].length, 2, result.output);
    const prose = await runPolicy(
        '// Prose mentions @ts-ignore and oxlint-disable as examples.\nvoid 1;',
    );
    assert.equal(prose.status, 0, prose.output);
});
