const C0_LAST = 31;
const DEL = 127;
const C1_LAST = 159;
const ERROR_TEXT_LIMIT = 4096;
export class ClientFailureError extends Error {
    beforeLaunch;
    definitiveCliDiagnosis;
    constructor(message, flags = {}) {
        super(message);
        this.name = 'ClientFailureError';
        this.beforeLaunch = flags.beforeLaunch ?? false;
        this.definitiveCliDiagnosis = flags.definitiveCliDiagnosis ?? false;
    }
    toString() {
        return `Error: ${this.message}`;
    }
}
export function cleanError(value) {
    let output = '';
    for (const character of String(value)) {
        const code = character.codePointAt(0) ?? 0;
        output += code <= C0_LAST || (code >= DEL && code <= C1_LAST) ? ' ' : character;
    }
    return output.replaceAll(/\s+/gu, ' ').slice(0, ERROR_TEXT_LIMIT).trim();
}
export async function awaitProcessOutcome(operation, deadline, state, mutation) {
    const result = await Promise.race([
        operation.then((value) => ({ value }), (error) => ({ error })),
        deadline.then(() => ({ timedOut: true })),
    ]);
    if ('timedOut' in result) {
        if (mutation) {
            throw new Error('Extstream apply timed out; the installation outcome is uncertain. ' +
                'Do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.');
        }
        throw new Error('Extstream command timed out after 30 seconds.');
    }
    if ('error' in result) {
        throw result.error;
    }
    if (state.cancelled && !mutation) {
        throw new Error('Extstream command was cancelled.');
    }
    return result.value;
}
function copyProcessFlags(error, beforeLaunch) {
    const message = cleanError(error instanceof Error ? error.message : error);
    if (error instanceof ClientFailureError) {
        return new ClientFailureError(message, {
            beforeLaunch: error.beforeLaunch || beforeLaunch,
            definitiveCliDiagnosis: error.definitiveCliDiagnosis,
        });
    }
    return new ClientFailureError(message, { beforeLaunch });
}
export function mapProcessFailure(error, state, mutation) {
    if (state.timedOut) {
        let message = 'Extstream command timed out after 30 seconds.';
        if (mutation) {
            message =
                state.child === undefined
                    ? 'Extstream command timed out before launch; no installation change was started.'
                    : 'Extstream apply timed out; the installation outcome is uncertain. Do not retry automatically. Inspect with extstream list, extstream doctor, and extstream recover --dry-run.';
        }
        return new ClientFailureError(message, { beforeLaunch: state.child === undefined });
    }
    if (state.cancelled) {
        return new ClientFailureError('Extstream command was cancelled.', {
            beforeLaunch: state.child === undefined,
        });
    }
    if (error instanceof Error && error.message === 'deadline') {
        return new Error('Extstream command timed out after 30 seconds.');
    }
    if (error instanceof Error && error.message === 'cancelled') {
        return new Error('Extstream command was cancelled.');
    }
    return copyProcessFlags(error, state.child === undefined);
}
