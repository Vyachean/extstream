import { readFile, readdir } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parse } from '@babel/parser';
import { expectedSources } from './companion-typescript-map.mjs';

const root = path.resolve(
    process.argv[2] ?? path.join(fileURLToPath(new URL('.', import.meta.url)), '..'),
);
const directory = path.join(root, 'companion');
const sources = new Set(expectedSources);
const entrypoints = new Map([
    ['extension.ts', 'shell'],
    ['prefs.ts', 'prefs'],
    ['install-link-app.ts', 'app'],
]);
const allowedExternal = {
    shell: new Set([
        'gi://Gio',
        'gi://GLib',
        'resource:///org/gnome/shell/extensions/extension.js',
        'resource:///org/gnome/shell/ui/main.js',
    ]),
    prefs: new Set([
        'gi://Adw',
        'gi://Gio',
        'gi://GLib',
        'gi://Gtk',
        'gi://Pango',
        'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js',
    ]),
    app: new Set(['gi://Adw', 'gi://Gio', 'gi://GLib', 'gi://Gtk', 'gi://Pango', 'system']),
};
const diagnostics = [];
const graph = new Map();

function report(file, message) {
    diagnostics.push(`${file}: ${message}`);
}

function literalValue(node) {
    if (node?.type === 'StringLiteral') return node.value;
    if (node?.type === 'TSLiteralType' && node.literal?.type === 'StringLiteral')
        return node.literal.value;
    return null;
}

function visit(node, callback) {
    if (!node || typeof node !== 'object') return;
    if (typeof node.type === 'string') callback(node);
    for (const [key, value] of Object.entries(node)) {
        if (['loc', 'start', 'end', 'extra', 'comments', 'tokens'].includes(key)) continue;
        if (Array.isArray(value)) value.forEach((child) => visit(child, callback));
        else if (value && typeof value === 'object') visit(value, callback);
    }
}

function typeOnlyDeclaration(node) {
    if (node.importKind === 'type' || node.exportKind === 'type') return true;
    return (
        (node.specifiers ?? []).length > 0 &&
        node.specifiers.every(
            (specifier) => specifier.importKind === 'type' || specifier.exportKind === 'type',
        )
    );
}

function resolveLocal(file, specifier) {
    if (!specifier.startsWith('./') || specifier.startsWith('../') || !specifier.endsWith('.js')) {
        report(file, `local import must be an exact sibling .js specifier: ${specifier}`);
        return null;
    }
    const target = path.basename(specifier).replace(/\.js$/u, '.ts');
    if (specifier !== `./${target.replace(/\.ts$/u, '.js')}` || !sources.has(target)) {
        report(file, `unresolved or non-production local import: ${specifier}`);
        return null;
    }
    return target;
}

async function collect(file) {
    const source = await readFile(path.join(directory, file), 'utf8');
    let ast;
    try {
        ast = parse(source, { sourceType: 'module', plugins: ['typescript'] });
    } catch (error) {
        report(file, `cannot parse TypeScript: ${error.message}`);
        return [];
    }
    const edges = [];
    function add(specifier, kind, typeOnly) {
        if (specifier === null) {
            report(file, 'computed runtime import is forbidden');
            return;
        }
        if (specifier.startsWith('.') || specifier.startsWith('/')) {
            const target = resolveLocal(file, specifier);
            if (target) edges.push({ target, kind, typeOnly });
            return;
        }
        edges.push({ target: specifier, kind, typeOnly, external: true });
    }
    visit(ast, (node) => {
        if (
            node.type === 'ImportDeclaration' ||
            node.type === 'ExportNamedDeclaration' ||
            node.type === 'ExportAllDeclaration'
        ) {
            if (node.source) add(literalValue(node.source), 'static', typeOnlyDeclaration(node));
        } else if (node.type === 'TSImportType') {
            add(literalValue(node.argument), 'type', true);
        } else if (
            node.type === 'TSImportEqualsDeclaration' &&
            node.moduleReference?.type === 'TSExternalModuleReference'
        ) {
            add(literalValue(node.moduleReference.expression), 'static', node.isTypeOnly === true);
        } else if (node.type === 'ImportExpression') {
            add(literalValue(node.source), 'dynamic', false);
        } else if (node.type === 'CallExpression' && node.callee?.type === 'Import') {
            add(literalValue(node.arguments[0]), 'dynamic', false);
        } else if (
            node.type === 'CallExpression' &&
            node.callee?.type === 'Identifier' &&
            node.callee.name === 'require'
        ) {
            report(file, 'CommonJS require is forbidden; use a reviewed ESM import');
        }
    });
    graph.set(file, edges);
    return edges;
}

for (const file of expectedSources) await collect(file);
const actual = (await readdir(directory)).filter((name) => name.endsWith('.ts')).sort();
if (JSON.stringify(actual) !== JSON.stringify(expectedSources)) {
    report('companion', 'TypeScript authorities differ from the reviewed runtime mapping');
}
for (const file of actual) if (!graph.has(file)) await collect(file);

for (const [file, edges] of graph) {
    for (const edge of edges) {
        if (
            edge.external &&
            ['node:', 'npm:', 'file:', 'https:', 'http:'].some((prefix) =>
                edge.target.startsWith(prefix),
            )
        ) {
            report(file, `Node, package, or URL import is forbidden: ${edge.target}`);
        }
    }
}

function reachable(start, includeTypes) {
    const seen = new Set();
    const pending = [start];
    while (pending.length > 0) {
        const file = pending.pop();
        if (seen.has(file)) continue;
        seen.add(file);
        for (const edge of graph.get(file) ?? []) {
            if (edge.external || (!includeTypes && edge.typeOnly)) continue;
            pending.push(edge.target);
        }
    }
    return seen;
}

for (const [entry, world] of entrypoints) {
    for (const file of reachable(entry, true)) {
        for (const edge of graph.get(file) ?? []) {
            if (!edge.external) continue;
            if (!allowedExternal[world].has(edge.target))
                report(file, `${world} process rejects external import ${edge.target}`);
        }
        if (
            world === 'shell' &&
            /^(?:prefs|install-link-app|install-link|preferences-)/u.test(file)
        ) {
            report(file, `Shell entrypoint reaches GTK/preferences module from ${entry}`);
        }
        if (world !== 'shell' && (file === 'extension.ts' || file === 'poll.ts')) {
            report(file, `${world} entrypoint reaches Shell runtime module ${file}`);
        }
    }
}

const allReachable = new Set(
    [...entrypoints.keys()].flatMap((entry) => [...reachable(entry, false)]),
);
for (const file of actual) {
    if (!allReachable.has(file))
        report(file, 'orphan production runtime module is unreachable from all entrypoints');
}

function detectCycles(typeEdges) {
    const state = new Map();
    const stack = [];
    function walk(file) {
        state.set(file, 1);
        stack.push(file);
        for (const edge of graph.get(file) ?? []) {
            if (edge.external || (!typeEdges && edge.typeOnly)) continue;
            if (state.get(edge.target) === 1) {
                const cycle = [...stack.slice(stack.indexOf(edge.target)), edge.target].join(
                    ' -> ',
                );
                report(file, `${typeEdges ? 'architecture' : 'runtime'} import cycle: ${cycle}`);
            } else if (!state.has(edge.target)) walk(edge.target);
        }
        stack.pop();
        state.set(file, 2);
    }
    for (const file of graph.keys()) if (!state.has(file)) walk(file);
}

detectCycles(false);
detectCycles(true);
if (diagnostics.length > 0) {
    for (const diagnostic of diagnostics) console.error(`Companion graph: ${diagnostic}`);
    process.exitCode = 1;
}
