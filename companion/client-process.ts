import Gio from 'gi://Gio';
import { reject } from './client-json.js';
import { awaitProcessOutcome, mapProcessFailure } from './client-errors.js';
import { cleanupChild, closeChildInput, settleChild } from './client-io.js';
import { TrackedSources, type SourceObserver } from './client-sources.js';
import { queryMetadata, validateExecutable, type MetadataQuery } from './client-trust.js';
import { subprocessPipeFlags } from './client-flags.js';

const DEFAULT_DEADLINE_MS = 30_000;
export interface ClientDependencies {
    readonly metadata?: MetadataQuery;
    readonly deadlineMs?: number;
    readonly sourceObserver?: SourceObserver;
}
interface ProcessState {
    cancelled: boolean;
    child: Gio.Subprocess | undefined;
    operation: Promise<string> | undefined;
    readonly sources: Set<number>;
    stderr: Gio.InputStream | undefined;
    stdin: Gio.OutputStream | undefined;
    stdout: Gio.InputStream | undefined;
    timedOut: boolean;
}

function disconnectCancellation(
    externalCancellable: Gio.Cancellable | null,
    cancelHandler: number,
): void {
    if (cancelHandler !== 0 && externalCancellable !== null) {
        try {
            externalCancellable.disconnect(cancelHandler);
        } catch {
            // Cancellation handler cleanup is best effort.
        }
    }
}

export class ClientProcess {
    private activeOwner: object | null = null;
    private readonly metadata: MetadataQuery;
    private readonly deadlineMs: number;
    private readonly trackedSources: TrackedSources;

    public constructor(dependencies: ClientDependencies = {}) {
        this.metadata = dependencies.metadata ?? queryMetadata;
        this.deadlineMs = dependencies.deadlineMs ?? DEFAULT_DEADLINE_MS;
        this.trackedSources = new TrackedSources(dependencies.sourceObserver);
        if (!Number.isInteger(this.deadlineMs) || this.deadlineMs < 1) {
            reject('Invalid Extstream client deadline.');
        }
    }

    public validateExecutable(path: string, cancellable: Gio.Cancellable | null): Promise<string> {
        if (typeof path !== 'string') {
            reject('Configured Extstream executable path must be a string.');
        }
        return validateExecutable(path, cancellable, this.metadata);
    }

    public run(
        executablePath: string,
        argv: readonly string[],
        externalCancellable: Gio.Cancellable | null,
        input: Uint8Array | null = null,
        mutation = false,
    ): Promise<string> {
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

    private async runOwned(
        owner: object,
        executablePath: string,
        argv: readonly string[],
        externalCancellable: Gio.Cancellable | null,
        input: Uint8Array | null,
        mutation: boolean,
    ): Promise<string> {
        const state: ProcessState = {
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
            cancelHandler = ClientProcess.connectCancellation(
                externalCancellable,
                validationCancellable,
                state,
                mutation,
            );
            return await this.performOwned(
                owner,
                state,
                executablePath,
                argv,
                input,
                mutation,
                validationCancellable,
                ioCancellable,
            );
        } catch (error: unknown) {
            this.startCleanup(owner, state, ioCancellable, mutation);
            throw mapProcessFailure(error, state, mutation);
        } finally {
            disconnectCancellation(externalCancellable, cancelHandler);
            this.trackedSources.removeAll(state.sources);
            await this.finishSettlement(owner, state, mutation);
        }
    }

    private async performOwned(
        owner: object,
        state: ProcessState,
        executablePath: string,
        argv: readonly string[],
        input: Uint8Array | null,
        mutation: boolean,
        validationCancellable: Gio.Cancellable,
        ioCancellable: Gio.Cancellable | null,
    ): Promise<string> {
        const deadline = this.deadline(
            state,
            validationCancellable,
            ioCancellable,
            mutation,
            input,
        );
        const validation = await Promise.race([
            validateExecutable(executablePath, validationCancellable, this.metadata).then(
                (value) => ({ value }),
            ),
            deadline.then(() => ({ timedOut: true as const })),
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

    private static startChild(
        state: ProcessState,
        executable: string,
        argv: readonly string[],
        input: Uint8Array | null,
        cancellable: Gio.Cancellable | null,
    ): void {
        const child = Gio.Subprocess.new(
            [executable, ...argv],
            subprocessPipeFlags(input !== null),
        );
        state.child = child;
        state.stdout = child.get_stdout_pipe() ?? undefined;
        state.stderr = child.get_stderr_pipe() ?? undefined;
        if (input !== null) {
            state.stdin = child.get_stdin_pipe() ?? undefined;
        }
        if (
            state.stdout === undefined ||
            state.stderr === undefined ||
            (input !== null && state.stdin === undefined)
        ) {
            throw new Error('Extstream subprocess pipes are unavailable.');
        }
        state.operation = settleChild(
            child,
            state.stdout,
            state.stderr,
            state.stdin,
            input,
            cancellable,
        );
    }

    private startCleanup(
        owner: object,
        state: ProcessState,
        cancellable: Gio.Cancellable | null,
        mutation: boolean,
    ): void {
        if (state.child === undefined || state.operation !== undefined) {
            return;
        }
        state.operation = cleanupChild(
            state.child,
            state.stdout,
            state.stderr,
            state.stdin,
            cancellable,
            mutation,
        );
        this.releaseWhenSettled(owner, state.operation);
    }

    private async finishSettlement(
        owner: object,
        state: ProcessState,
        mutation: boolean,
    ): Promise<void> {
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

    private releaseWhenSettled(owner: object, operation: Promise<string>): void {
        operation.then(
            () => {
                this.release(owner);
            },
            () => {
                this.release(owner);
            },
        );
    }

    private static connectCancellation(
        external: Gio.Cancellable | null,
        validation: Gio.Cancellable,
        state: ProcessState,
        mutation: boolean,
    ): number {
        if (external === null) {
            return 0;
        }
        return external.connect(() => {
            state.cancelled = true;
            validation.cancel();
            if (!mutation) {
                try {
                    state.child?.force_exit();
                } catch {
                    // Cancellation remains recorded even if the child cannot be signalled.
                }
            }
        });
    }

    private deadline(
        state: ProcessState,
        validation: Gio.Cancellable,
        io: Gio.Cancellable | null,
        mutation: boolean,
        input: Uint8Array | null,
    ): Promise<void> {
        return new Promise((resolve) => {
            this.trackedSources.add(state.sources, this.deadlineMs, () => {
                state.timedOut = true;
                validation.cancel();
                io?.cancel();
                if (state.child !== undefined && !mutation) {
                    try {
                        state.child.force_exit();
                    } catch {
                        // Timeout cleanup continues if the child cannot be signalled.
                    }
                } else if (state.child !== undefined && input !== null) {
                    closeChildInput(state.child);
                }
                resolve();
            });
        });
    }

    private release(owner: object): void {
        if (this.activeOwner === owner) {
            this.activeOwner = null;
        }
    }
}
