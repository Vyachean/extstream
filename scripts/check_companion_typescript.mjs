import { spawnSync } from 'node:child_process';
import { mkdtemp, readFile, readdir, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDirectory = resolve(fileURLToPath(new URL('.', import.meta.url)));
const writeOutputs = process.argv[2] === '--write';
const repositoryRoot = resolve(
    (writeOutputs ? process.argv[3] : process.argv[2]) ?? join(scriptDirectory, '..'),
);
const companionDirectory = join(repositoryRoot, 'companion');
const expectedSources = [
    'client-errors.ts',
    'client-flags.ts',
    'client-io.ts',
    'client-json.ts',
    'client-operations.ts',
    'client-process.ts',
    'client-review.ts',
    'client-sources.ts',
    'client-trust.ts',
    'client-views.ts',
    'client.ts',
    'config.ts',
    'extension.ts',
    'install-link-app.ts',
    'install-link.ts',
    'poll.ts',
    'preferences-add-view.ts',
    'preferences-install-flow.ts',
    'preferences-operation.ts',
    'preferences-overview.ts',
    'preferences-presentation.ts',
    'preferences-refresh.ts',
    'preferences-source-flow.ts',
    'preferences-source-list.ts',
    'preferences-source-review.ts',
    'preferences-source-view.ts',
    'preferences-ui.d.ts',
    'preferences-window-lifecycle.ts',
];
const expectedOutputs = [
    'client-errors.js',
    'client-flags.js',
    'client-io.js',
    'client-json.js',
    'client-operations.js',
    'client-process.js',
    'client-review.js',
    'client-sources.js',
    'client-trust.js',
    'client-views.js',
    'client.js',
    'config.js',
    'extension.js',
    'install-link-app.js',
    'install-link.js',
    'poll.js',
    'preferences-add-view.js',
    'preferences-install-flow.js',
    'preferences-operation.js',
    'preferences-overview.js',
    'preferences-presentation.js',
    'preferences-refresh.js',
    'preferences-source-flow.js',
    'preferences-source-list.js',
    'preferences-source-review.js',
    'preferences-source-view.js',
    'preferences-window-lifecycle.js',
];
const legacyJavaScript = ['prefs.js', 'preferences-ui.js'];
const companionTestJavaScript = ['test-client.js'];
const expectedJavaScript = [
    ...expectedOutputs,
    ...legacyJavaScript,
    ...companionTestJavaScript,
].sort();

function fail(message) {
    console.error(`Companion TypeScript drift: ${message}`);
    process.exitCode = 1;
}

const sourceNames = (await readdir(companionDirectory))
    .filter((name) => name.endsWith('.ts'))
    .sort();
if (JSON.stringify(sourceNames) !== JSON.stringify(expectedSources)) {
    fail(
        `TypeScript sources must be exactly ${expectedSources.join(', ')}; found ${sourceNames.join(', ') || '(none)'}`,
    );
}

const compiler = join(repositoryRoot, 'node_modules', 'typescript', 'bin', 'tsc');
try {
    await stat(compiler);
} catch {
    fail('pinned TypeScript compiler is missing; run npm ci');
    process.exit(1);
}

const outputDirectory = await mkdtemp(join(tmpdir(), 'extstream-companion-ts-'));
try {
    const result = spawnSync(
        process.execPath,
        [compiler, '--project', join(repositoryRoot, 'tsconfig.json'), '--outDir', outputDirectory],
        { cwd: repositoryRoot, encoding: 'utf8' },
    );
    if (result.status !== 0) {
        process.stderr.write(result.stdout);
        process.stderr.write(result.stderr);
        process.exitCode = result.status ?? 1;
    } else {
        const emittedNames = (await readdir(outputDirectory)).sort();
        if (JSON.stringify(emittedNames) !== JSON.stringify(expectedOutputs)) {
            fail(
                `clean emit must contain exactly ${expectedOutputs.join(', ')}; found ${emittedNames.join(', ') || '(none)'}`,
            );
        } else {
            for (const name of expectedOutputs) {
                const emitted = await readFile(join(outputDirectory, name));
                let checkedIn;
                if (writeOutputs) {
                    await writeFile(join(companionDirectory, name), emitted);
                    continue;
                }
                try {
                    checkedIn = await readFile(join(companionDirectory, name));
                } catch {
                    fail(`missing generated companion/${name}`);
                    continue;
                }
                if (!emitted.equals(checkedIn))
                    fail(`companion/${name} differs from clean TypeScript output`);
            }
            if (expectedOutputs.some((name) => legacyJavaScript.includes(name))) {
                fail('generated outputs overlap the explicit legacy JavaScript allowlist');
            }
            const companionJavaScript = (await readdir(companionDirectory))
                .filter((name) => name.endsWith('.js'))
                .sort();
            if (JSON.stringify(companionJavaScript) !== JSON.stringify(expectedJavaScript)) {
                fail(
                    `companion JavaScript files must be exactly ${expectedJavaScript.join(', ')}; found ${companionJavaScript.join(', ') || '(none)'}`,
                );
            }
        }
    }
} finally {
    await rm(outputDirectory, { recursive: true, force: true });
}
