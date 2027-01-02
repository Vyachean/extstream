import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import test from 'node:test';

const root = path.resolve(import.meta.dirname, '../..');
const cases = [
    ['consistent-type-assertions', 'const value = "ok" as string;'],
    ['no-non-null-assertion', 'declare const value: string | undefined; value!;'],
    [
        'switch-exhaustiveness-check',
        "type State = 'ready' | 'done'; function render(state: State): string { switch (state) { case 'ready': return 'ready'; default: return 'fallback'; } } void render;",
    ],
    [
        'ban-ts-comment',
        '// @ts-ignore -- intentional fixture directive\nconst value: string = "ok";',
    ],
] as const;
const namespaces = ['', 'typescript/', '@typescript-eslint/'] as const;

async function check(
    source: string,
    script: string,
): Promise<{ status: number | null; output: string }> {
    const directory = await mkdtemp(path.join(tmpdir(), 'extstream-protected-rule-'));
    const file = path.join(directory, 'fixture.ts');
    try {
        await writeFile(file, source);
        const command =
            script === 'oxlint'
                ? [
                      path.join(root, 'node_modules/oxlint/bin/oxlint'),
                      '--config',
                      path.join(root, '.oxlintrc.json'),
                      '--type-aware',
                      '--format=unix',
                      '--max-warnings=0',
                      '--report-unused-disable-directives-severity',
                      'error',
                      file,
                  ]
                : [path.join(root, 'scripts/check_typescript_policy.mjs'), file];
        const result = spawnSync(process.execPath, command, { cwd: root, encoding: 'utf8' });
        return { output: `${result.stdout}${result.stderr}`, status: result.status };
    } finally {
        await rm(directory, { force: true, recursive: true });
    }
}

await test('policy rejects protected rule names Oxlint natively matches by base name', async (context) => {
    await Promise.all(
        cases.flatMap(([rule, violation]) =>
            namespaces.map((namespace) =>
                context.test(`${namespace}${rule}`, async () => {
                    const source = `// oxlint-disable-next-line ${namespace}${rule} -- intentional test reason\n${violation}`;
                    const baseline = await check(violation, 'oxlint');
                    assert.match(
                        baseline.output,
                        new RegExp(`\\[Error/typescript\\(${rule}\\)\\]`, 'u'),
                    );
                    const native = await check(source, 'oxlint');
                    assert.doesNotMatch(
                        native.output,
                        new RegExp(`\\[Error/typescript\\(${rule}\\)\\]`, 'u'),
                    );
                    const policy = await check(source, 'policy');
                    assert.equal(policy.status, 1, policy.output);
                    assert.match(policy.output, /policy-critical TypeScript rules/u);
                }),
            ),
        ),
    );
});
