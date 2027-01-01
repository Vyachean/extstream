import Gio from 'gi://Gio';
import { reject } from './client-json.js';
import { awaitProcessOutcome, mapProcessFailure } from './client-errors.js';
import { cleanupChild, closeChildInput, settleChild } from './client-io.js';
import { TrackedSources } from './client-sources.js';
import { queryMetadata, validateExecutable } from './client-trust.js';
const DEFAULT_DEADLINE_MS = 30_000;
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
        return validateExecutable(path, cancellable, this.metadata);
    }
    run(executablePath, argv, externalCancellable, input = null, mutation = false) {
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
        const cancelHandler = ClientProcess.connectCancellation(externalCancellable, validationCancellable, state, mutation);
        try {
            return await this.performOwned(owner, state, executablePath, argv, input, mutation, validationCancellable, ioCancellable);
        }
        catch (error) {
            this.startCleanup(owner, state, ioCancellable, mutation);
            throw mapProcessFailure(error, state, mutation);
        }
        finally {
            if (cancelHandler !== 0 && externalCancellable !== null) {
                externalCancellable.disconnect(cancelHandler);
            }
            this.trackedSources.removeAll(state.sources);
            await this.finishSettlement(owner, state, mutation);
        }
    }
    async performOwned(owner, state, executablePath, argv, input, mutation, validationCancellable, ioCancellable) {
        const deadline = this.deadline(state, validationCancellable, ioCancellable, mutation, input);
        const executable = await this.validateBeforeLaunch(executablePath, validationCancellable, deadline, state);
        ClientProcess.throwIfStopped(state);
        ClientProcess.startChild(state, executable, argv, input, ioCancellable);
        const { operation } = state;
        if (operation === undefined) {
            throw new Error('Extstream subprocess operation did not start.');
        }
        operation.then(() => {
            this.release(owner);
        }, () => {
            this.release(owner);
        });
        const output = await awaitProcessOutcome(operation, deadline, state, mutation);
        return output;
    }
    static startChild(state, executable, argv, input, cancellable) {
        const child = Gio.Subprocess.new([executable, ...argv], Gio.SubprocessFlags.STDOUT_PIPE |
            Gio.SubprocessFlags.STDERR_PIPE |
            (input === null ? Gio.SubprocessFlags.NONE : Gio.SubprocessFlags.STDIN_PIPE));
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
        state.operation.then(() => {
            this.release(owner);
        }, () => {
            this.release(owner);
        });
    }
    async finishSettlement(owner, state, mutation) {
        if (state.operation === undefined) {
            this.release(owner);
            return;
        }
        if (!mutation && (state.cancelled || state.timedOut)) {
            await this.trackedSources.settleGrace(state.operation, state.sources);
        }
    }
    static connectCancellation(external, validation, state, mutation) {
        if (external === null) {
            return 0;
        }
        return external.connect(() => {
            state.cancelled = true;
            validation.cancel();
            if (!mutation) {
                state.child?.force_exit();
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
                    state.child.force_exit();
                }
                else if (state.child !== undefined && input !== null) {
                    closeChildInput(state.child);
                }
                resolve();
            });
        });
    }
    async validateBeforeLaunch(path, cancellable, deadline, state) {
        const result = await Promise.race([
            validateExecutable(path, cancellable, this.metadata).then((value) => ({ value })),
            deadline.then(() => ({ timedOut: true })),
        ]);
        if ('timedOut' in result) {
            throw new Error('deadline');
        }
        ClientProcess.throwIfStopped(state);
        return result.value;
    }
    static throwIfStopped(state) {
        if (state.cancelled) {
            throw new Error('cancelled');
        }
        if (state.timedOut) {
            throw new Error('deadline');
        }
    }
    release(owner) {
        if (this.activeOwner === owner) {
            this.activeOwner = null;
        }
    }
}
