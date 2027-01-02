import { readdir, readFile, stat } from 'node:fs/promises';
import path from 'node:path';
import { parse } from '@babel/parser';

const minimumReasonLength = 12;
const suppressionPattern = /\b(?:oxlint|eslint)-disable(?:-next-line|-line)?\b/gu;
const tsExpectationPattern = /@ts-expect-error\b/gu;

function commentsIn(source) {
    return parse(source, { sourceType: 'unambiguous', plugins: ['typescript'] }).comments.map(
        (comment) => ({ text: comment.value, line: comment.loc?.start.line ?? 1 }),
    );
}

function checkComment(pathName, comment) {
    const diagnostics = [];
    const text = comment.text;
    for (const match of text.matchAll(tsExpectationPattern)) {
        const explanation = text.slice((match.index ?? 0) + match[0].length).trim();
        const reason = explanation.startsWith('--') ? explanation.slice(2).trim() : explanation;
        if (reason.length < minimumReasonLength) {
            diagnostics.push(
                `${pathName}:${comment.line}: @ts-expect-error requires a meaningful reason (at least ${minimumReasonLength} characters)`,
            );
        }
    }
    for (const match of text.matchAll(suppressionPattern)) {
        const directiveStart = (match.index ?? 0) + match[0].length;
        const rest = text.slice(directiveStart).split(/\r?\n/u, 1)[0].trim();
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
                `${pathName}:${comment.line}: Oxlint suppression requires explicit rule IDs`,
            );
        }
        if (reason.length < minimumReasonLength) {
            diagnostics.push(
                `${pathName}:${comment.line}: Oxlint suppression requires a meaningful reason (at least ${minimumReasonLength} characters)`,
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
