import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { appendFile, cp, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

const repositoryRoot = process.cwd();
const checker = path.join(repositoryRoot, 'scripts', 'check_companion_graph.mjs');

interface Fixture {
    readonly companion: string;
    readonly root: string;
}

async function fixture(): Promise<Fixture> {
    const root = await mkdtemp(path.join(tmpdir(), 'extstream-companion-graph-'));
    const companion = path.join(root, 'companion');
    await cp(path.join(repositoryRoot, 'companion'), companion, { recursive: true });
    return { companion, root };
}

function run(root: string): { readonly status: number | null; readonly output: string } {
    const result = spawnSync(process.execPath, [checker, root], { encoding: 'utf8' });
    return { output: `${result.stdout}${result.stderr}`, status: result.status };
}

async function withFixture(action: (value: Fixture) => Promise<void>): Promise<void> {
    const value = await fixture();
    try {
        await action(value);
    } finally {
        await rm(value.root, { force: true, recursive: true });
    }
}

await test('actual companion graph is legal and has exact GJS entrypoint externals', async () => {
    const value = await fixture();
    try {
        const result = run(value.root);
        assert.equal(result.status, 0, result.output);
    } finally {
        await rm(value.root, { force: true, recursive: true });
    }
});

const failures = [
    [
        'direct Shell to GTK',
        "import Adw from 'gi://Adw';\n",
        /shell process rejects external import gi:\/\/Adw/u,
    ],
    [
        'Shell through shared prefs module',
        "import './preferences-window-lifecycle.js';\n",
        /Shell entrypoint reaches GTK\/preferences module from extension\.ts/u,
    ],
    [
        'prefs to Shell',
        "import './extension.js';\n",
        /prefs entrypoint reaches Shell runtime module extension\.ts/u,
    ],
    [
        'dynamic forbidden boundary',
        "void import('./preferences-ui.js');\n",
        /shell process rejects external import gi:\/\/Adw/u,
    ],
    [
        'unresolved type import',
        "import type { Missing } from './missing.js';\nvoid (0 as const);\n",
        /unresolved or non-production local import/u,
    ],
    [
        'unresolved inline type import',
        "type Missing = import('./missing.js').Missing;\n",
        /unresolved or non-production local import: \.\/missing\.js/u,
    ],
    ['relative traversal', "import '../companion/client.js';\n", /exact sibling \.js specifier/u],
    ['test module', "import './test-client.js';\n", /unresolved or non-production local import/u],
    ['Node builtin', "import fs from 'node:fs';\nvoid fs;\n", /Node, package, or URL import/u],
    ['CommonJS require', "void require('node:fs');\n", /CommonJS require is forbidden/u],
    [
        'npm package',
        "import fs from 'some-package';\nvoid fs;\n",
        /process rejects external import some-package/u,
    ],
    [
        'unknown native import',
        "import X from 'gi://Unknown';\nvoid X;\n",
        /process rejects external import gi:\/\/Unknown/u,
    ],
    [
        'nonliteral dynamic import',
        'void import(moduleName);\n',
        /computed runtime import is forbidden/u,
    ],
    ['orphan runtime authority', null, /orphan production runtime module/u],
] as const;

await Promise.all(
    failures.map(([name, source, diagnostic]) =>
        test(`${name} is rejected by the graph gate`, async () => {
            await withFixture(async ({ companion, root }) => {
                let file = 'extension.ts';
                if (name === 'prefs to Shell') {
                    file = 'prefs.ts';
                } else if (name === 'Shell through shared prefs module') {
                    file = 'client.ts';
                } else if (name === 'unresolved inline type import') {
                    file = 'client-errors.ts';
                }
                await (source === null
                    ? writeFile(path.join(companion, 'orphan.ts'), 'export {};\n')
                    : appendFile(path.join(companion, file), `\n${source}`));
                const result = run(root);
                assert.notEqual(result.status, 0, result.output);
                assert.match(result.output, diagnostic);
            });
        }),
    ),
);

await test('static, re-export, and dynamic runtime cycles are rejected', async (context) => {
    const cases = [
        "import './client.js';\n",
        "export { readView } from './client.js';\n",
        "void import('./client.js');\n",
    ] as const;
    await Promise.all(
        cases.map((source) =>
            context.test(source.trim(), async () => {
                await withFixture(async ({ companion, root }) => {
                    await appendFile(
                        path.join(companion, 'client.ts'),
                        `\n${source.replace("'./client.js'", "'./extension.js'")}`,
                    );
                    const result = run(root);
                    assert.notEqual(result.status, 0, result.output);
                    assert.match(result.output, /runtime import cycle/u);
                });
            }),
        ),
    );
});

await test('type-only backedge is diagnosed as an architecture cycle', async () => {
    await withFixture(async ({ companion, root }) => {
        await appendFile(
            path.join(companion, 'client-operations.ts'),
            "\nimport type { CompanionClient } from './client.js';\nvoid (null as CompanionClient | null);\n",
        );
        const result = run(root);
        assert.notEqual(result.status, 0, result.output);
        assert.match(result.output, /architecture import cycle/u);
        assert.doesNotMatch(result.output, /runtime import cycle/u);
    });
});

await test('inline type import cycles are diagnosed with the resolved source', async () => {
    await withFixture(async ({ companion, root }) => {
        await appendFile(
            path.join(companion, 'client-errors.ts'),
            "\ntype FixtureReview = import('./client-review.js').ClientReview;\n",
        );
        await appendFile(
            path.join(companion, 'client-review.ts'),
            "\ntype FixtureError = import('./client-errors.js').ClientError;\n",
        );
        const result = run(root);
        assert.notEqual(result.status, 0, result.output);
        assert.ok(
            result.output.includes(
                'Companion graph: client-review.ts: architecture import cycle: client-errors.ts -> client-review.ts -> client-errors.ts',
            ),
            result.output,
        );
        assert.doesNotMatch(result.output, /computed runtime import is forbidden/u);
    });
});

await test('legal type-only dependencies remain accepted', async () => {
    await withFixture(async ({ companion, root }) => {
        await appendFile(
            path.join(companion, 'client-errors.ts'),
            "\nimport type { SourceRow as FixtureSourceRow } from './client-views.js';\nvoid (null as FixtureSourceRow | null);\n",
        );
        const result = run(root);
        assert.equal(result.status, 0, result.output);
        await appendFile(
            path.join(companion, 'client-errors.ts'),
            "\ntype InlineSourceRow = import('./client-views.js').SourceRow;\n",
        );
        const inlineResult = run(root);
        assert.equal(inlineResult.status, 0, inlineResult.output);
    });
});

await test('inline type import and export specifiers retain runtime edges', async (context) => {
    const sources = [
        "import { type ClientError } from './client-errors.js';\nvoid (0 as ClientError | 0);\n",
        "import {} from './client-errors.js';\n",
        "import { type ClientError, value } from './client-errors.js';\nvoid (0 as ClientError | typeof value);\n",
        "export { type ClientError } from './client-errors.js';\n",
    ] as const;
    await Promise.all(
        sources.map((source) =>
            context.test(source.trim(), async () => {
                await withFixture(async ({ companion, root }) => {
                    await appendFile(path.join(companion, 'client-review.ts'), `\n${source}`);
                    await appendFile(
                        path.join(companion, 'client-errors.ts'),
                        "\nimport './client-review.js';\n",
                    );
                    const result = run(root);
                    assert.notEqual(result.status, 0, result.output);
                    assert.ok(
                        result.output.includes(
                            'Companion graph: client-review.ts: runtime import cycle: client-errors.ts -> client-review.ts -> client-errors.ts',
                        ),
                        result.output,
                    );
                });
            }),
        ),
    );
});

await test('whole type import and export declarations have no runtime edge', async (context) => {
    const sources = [
        "import type { ClientError } from './client-errors.js';\nvoid (0 as ClientError | 0);\n",
        "export type { ClientError } from './client-errors.js';\n",
    ] as const;
    await Promise.all(
        sources.map((source) =>
            context.test(source.trim(), async () => {
                await withFixture(async ({ companion, root }) => {
                    await appendFile(path.join(companion, 'client-review.ts'), `\n${source}`);
                    await appendFile(
                        path.join(companion, 'client-errors.ts'),
                        "\nimport './client-review.js';\n",
                    );
                    const result = run(root);
                    assert.match(result.output, /architecture import cycle/u);
                    assert.doesNotMatch(result.output, /runtime import cycle/u);
                });
            }),
        ),
    );
});
