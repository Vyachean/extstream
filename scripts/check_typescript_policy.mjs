import { readFile } from 'node:fs/promises';

const minimumReasonLength = 12;

function commentsIn(source) {
    const comments = [];
    let index = 0;
    while (index < source.length) {
        const character = source[index];
        const next = source[index + 1];
        if (character === '"' || character === "'" || character === '`') {
            const quote = character;
            index += 1;
            while (index < source.length) {
                if (source[index] === '\\') index += 2;
                else if (source[index] === quote) {
                    index += 1;
                    break;
                } else index += 1;
            }
        } else if (character === '/' && next === '/') {
            const start = index;
            index += 2;
            while (index < source.length && source[index] !== '\n' && source[index] !== '\r')
                index += 1;
            comments.push({
                text: source.slice(start, index),
                line: source.slice(0, start).split('\n').length,
            });
        } else if (character === '/' && next === '*') {
            const start = index;
            index += 2;
            while (index < source.length && !(source[index] === '*' && source[index + 1] === '/'))
                index += 1;
            index = Math.min(source.length, index + 2);
            comments.push({
                text: source.slice(start, index),
                line: source.slice(0, start).split('\n').length,
            });
        } else index += 1;
    }
    return comments;
}

export function checkSource(path, source) {
    const diagnostics = [];
    for (const comment of commentsIn(source)) {
        if (!/\boxlint-disable(?:-next-line|-line)?\b/.test(comment.text)) continue;
        const marker = comment.text.indexOf('oxlint-disable');
        const directive = comment.text.slice(marker);
        const reason = directive.match(/--([\s\S]*)$/)?.[1]?.trim() ?? '';
        if (reason.length < minimumReasonLength) {
            diagnostics.push(
                `${path}:${comment.line}: Oxlint suppression requires a meaningful reason (at least ${minimumReasonLength} characters)`,
            );
        }
    }
    return diagnostics;
}

const paths = process.argv.slice(2);
if (paths.length === 0) {
    console.error('usage: node scripts/check_typescript_policy.mjs <source files...>');
    process.exit(2);
}
for (const path of paths) {
    const source = await readFile(path, 'utf8');
    const diagnostics = checkSource(path, source);
    for (const diagnostic of diagnostics) console.error(diagnostic);
    if (diagnostics.length > 0) process.exitCode = 1;
}
