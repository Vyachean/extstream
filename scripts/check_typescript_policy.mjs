import { readdir, readFile, stat } from 'node:fs/promises';
import path from 'node:path';
import { parse } from '@babel/parser';

const minimumReasonLength = 12;
const suppressionPrefix = /^(?:oxlint|eslint)-disable(?:(-next-line|-line))?(?:\s|$)(.*)$/u;
const tsExpectationPrefix = /^@ts-expect-error\b(.*)$/u;
const prohibitedTsDirective = /^@(ts-ignore|ts-nocheck)\b/u;
const protectedRules = new Set([
    'typescript/consistent-type-assertions',
    'typescript/no-non-null-assertion',
    'typescript/switch-exhaustiveness-check',
    'typescript/ban-ts-comment',
]);

function commentsIn(source) {
    return parse(source, { sourceType: 'unambiguous', plugins: ['typescript'] }).comments.map(
        (comment) => ({ text: comment.value, line: comment.loc?.start.line ?? 1 }),
    );
}

function checkComment(pathName, comment) {
    const diagnostics = [];
    const lines = comment.text.split(/\r?\n/u);
    for (const [index, rawLine] of lines.entries()) {
        const line = rawLine.replace(/^\s*\*\s?/u, '').trim();
        const expectation = tsExpectationPrefix.exec(line);
        if (expectation) {
            const explanation = expectation[1].trim();
            const reason = explanation.startsWith('--') ? explanation.slice(2).trim() : explanation;
            if (reason.length < minimumReasonLength) {
                diagnostics.push(
                    `${pathName}:${comment.line + index}: @ts-expect-error requires a meaningful reason (at least ${minimumReasonLength} characters)`,
                );
            }
        }
        if (prohibitedTsDirective.test(line)) {
            diagnostics.push(
                `${pathName}:${comment.line + index}: ${line.match(prohibitedTsDirective)?.[1]} is prohibited`,
            );
        }
        const directive = suppressionPrefix.exec(line);
        if (!directive) continue;
        const scope = directive[1];
        const rest = directive[2].trim();
        const separator = rest.indexOf('--');
        const ruleText = (separator < 0 ? rest : rest.slice(0, separator)).trim();
        const reason = separator < 0 ? '' : rest.slice(separator + 2).trim();
        const rules = ruleText.split(/[\s,]+/u).filter(Boolean);
        const validRules =
            rules.length > 0 &&
            rules.every(
                (rule) =>
                    /^[\w@-]+(?:\/[\w@-]+)*$/u.test(rule) &&
                    rule !== '*' &&
                    rule.toLowerCase() !== 'all',
            );
        if (!validRules) {
            diagnostics.push(
                `${pathName}:${comment.line + index}: Oxlint suppression requires explicit rule IDs`,
            );
        }
        if (!scope) {
            diagnostics.push(
                `${pathName}:${comment.line + index}: Oxlint suppression must be line- or next-line-scoped`,
            );
        }
        if (rules.some((rule) => protectedRules.has(rule.toLowerCase()))) {
            diagnostics.push(
                `${pathName}:${comment.line + index}: Oxlint suppression cannot disable policy-critical TypeScript rules`,
            );
        }
        if (reason.length < minimumReasonLength) {
            diagnostics.push(
                `${pathName}:${comment.line + index}: Oxlint suppression requires a meaningful reason (at least ${minimumReasonLength} characters)`,
            );
        }
    }
    return diagnostics;
}

export function checkSource(pathName, source) {
    return commentsIn(source).flatMap((comment) => checkComment(pathName, comment));
}

async function sourceFiles(entry) {
    const info = await stat(entry);
    if (info.isFile()) return entry.endsWith('.ts') ? [entry] : [];
    const children = await readdir(entry, { withFileTypes: true });
    const nested = await Promise.all(
        children.map((child) => sourceFiles(path.join(entry, child.name))),
    );
    return nested.flat();
}

const entries = process.argv.slice(2);
if (entries.length === 0) {
    console.error(
        'usage: node scripts/check_typescript_policy.mjs <source files or directories...>',
    );
    process.exit(2);
}
const paths = (await Promise.all(entries.map(sourceFiles))).flat().sort();
let hasDiagnostics = false;
for (const pathName of paths) {
    const source = await readFile(pathName, 'utf8');
    const diagnostics = checkSource(pathName, source);
    for (const diagnostic of diagnostics) console.error(diagnostic);
    hasDiagnostics ||= diagnostics.length > 0;
}
if (hasDiagnostics) process.exitCode = 1;
