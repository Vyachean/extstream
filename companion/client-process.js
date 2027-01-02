import Gio from 'gi://Gio';
import { reject } from './client-json.js';
import { awaitProcessOutcome, mapProcessFailure } from './client-errors.js';
import { cleanupChild, closeChildInput, settleChild } from './client-io.js';
import { TrackedSources } from './client-sources.js';
import { queryMetadata, validateExecutable } from './client-trust.js';
import { subprocessPipeFlags } from './client-flags.js';
const DEFAULT_DEADLINE_MS = 30_000;
function disconnectCancellation(externalCancellable, cancelHandler) {
    if (cancelHandler !== 0 && externalCancellable !== null) {
        try {
            externalCancellable.disconnect(cancelHandler);
        }
        catch {
            // Cancellation handler cleanup is best effort.
        }
    }
}
export class ClientProcess {
    activeOwner = null;
    metadata;
    deadlineMs;
    trackedSources;
    constructor(dependencies = {}) {
        this.metadata = dependencies.metadata ?? queryMetadata;
        this.deadlineMs = dependencies.deadlineMs ?? DEFAULT_DEADLINE_MS;
        this.trackedSources = new TrackedSources(dependencies.sourceObserver);
        if (!Number.isInteger(this.deadlineMs) || this.deadlineMs < 1) {
            reject('Invalid Extstream client deadline.');
        }
    }
    validateExecutable(path, cancellable) {
        if (typeof path !== 'string') {
            reject('Configured Extstream executable path must be a string.');
        }
        return validateExecutable(path, cancellable, this.metadata);
    }
    run(executablePath, argv, externalCancellable, input = null, mutation = false) {
        if (typeof executablePath !== 'string') {
            reject('Configured Extstream executable path must be a string.');
        }
        if (this.activeOwner !== null) {
            reject('An Extstream operation is already in progress.');
        }
        if (externalCancellable !== null && externalCancellable.is_cancelled()) {
            reject('Extstream command was cancelled.');
        }
        const owner = {};
        this.activeOwner = owner;
        return this.runOwned(owner, executablePath, argv, externalCancellable, input, mutation);
    }
    async runOwned(owner, executablePath, argv, externalCancellable, input, mutation) {
        const state = {
            cancelled: false,
            child: undefined,
            operation: undefined,
            sources: new Set(),
            stderr: undefined,
            stdin: undefined,
            stdout: undefined,
            timedOut: false,
        };
        const validationCancellable = new Gio.Cancellable();
        const ioCancellable = mutation ? null : validationCancellable;
        let cancelHandler = 0;
        try {
            cancelHandler = ClientProcess.connectCancellation(externalCancellable, validationCancellable, state, mutation);
            return await this.performOwned(owner, state, executablePath, argv, input, mutation, validationCancellable, ioCancellable);
        }
        catch (error) {
            this.startCleanup(owner, state, ioCancellable, mutation);
            throw mapProcessFailure(error, state, mutation);
        }
        finally {
            disconnectCancellation(externalCancellable, cancelHandler);
            this.trackedSources.removeAll(state.sources);
            await this.finishSettlement(owner, state, mutation);
        }
    }
    async performOwned(owner, state, executablePath, argv, input, mutation, validationCancellable, ioCancellable) {
        const deadline = this.deadline(state, validationCancellable, ioCancellable, mutation, input);
        const validation = await Promise.race([
            validateExecutable(executablePath, validationCancellable, this.metadata).then((value) => ({ value })),
            deadline.then(() => ({ timedOut: true })),
        ]);
        if ('timedOut' in validation || state.timedOut) {
            throw new Error('deadline');
        }
        if (state.cancelled) {
            throw new Error('cancelled');
        }
        const executable = validation.value;
        ClientProcess.startChild(state, executable, argv, input, ioCancellable);
        const { operation } = state;
        if (operation === undefined) {
            throw new Error('Extstream subprocess operation did not start.');
        }
        this.releaseWhenSettled(owner, operation);
        const output = await awaitProcessOutcome(operation, deadline, state, mutation);
        return output;
    }
    static startChild(state, executable, argv, input, cancellable) {
        const child = Gio.Subprocess.new([executable, ...argv], subprocessPipeFlags(input !== null));
        state.child = child;
        state.stdout = child.get_stdout_pipe() ?? undefined;
        state.stderr = child.get_stderr_pipe() ?? undefined;
        if (input !== null) {
            state.stdin = child.get_stdin_pipe() ?? undefined;
        }
        if (state.stdout === undefined ||
            state.stderr === undefined ||
            (input !== null && state.stdin === undefined)) {
            throw new Error('Extstream subprocess pipes are unavailable.');
        }
        state.operation = settleChild(child, state.stdout, state.stderr, state.stdin, input, cancellable);
    }
    startCleanup(owner, state, cancellable, mutation) {
        if (state.child === undefined || state.operation !== undefined) {
            return;
        }
        state.operation = cleanupChild(state.child, state.stdout, state.stderr, state.stdin, cancellable, mutation);
        this.releaseWhenSettled(owner, state.operation);
    }
    async finishSettlement(owner, state, mutation) {
        if (state.operation === undefined) {
            this.release(owner);
            return;
        }
        if (mutation) {
            return;
        }
        if (state.cancelled || state.timedOut) {
            await this.trackedSources.settleGrace(state.operation, state.sources);
        }
    }
    releaseWhenSettled(owner, operation) {
        operation.then(() => {
            this.release(owner);
        }, () => {
            this.release(owner);
        });
    }
    static connectCancellation(external, validation, state, mutation) {
        if (external === null) {
            return 0;
        }
        return external.connect(() => {
            state.cancelled = true;
            validation.cancel();
            if (!mutation) {
                try {
                    state.child?.force_exit();
                }
                catch {
                    // Cancellation remains recorded even if the child cannot be signalled.
                }
            }
        });
    }
    deadline(state, validation, io, mutation, input) {
        return new Promise((resolve) => {
            this.trackedSources.add(state.sources, this.deadlineMs, () => {
                state.timedOut = true;
                validation.cancel();
                io?.cancel();
                if (state.child !== undefined && !mutation) {
                    try {
                        state.child.force_exit();
                    }
                    catch {
                        // Timeout cleanup continues if the child cannot be signalled.
                    }
                }
                else if (state.child !== undefined && input !== null) {
                    closeChildInput(state.child);
                }
                resolve();
            });
        });
    }
    release(owner) {
        if (this.activeOwner === owner) {
            this.activeOwner = null;
        }
    }
}
