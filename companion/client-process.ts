import Gio from 'gi://Gio';
import { reject } from './client-json.js';
import { awaitProcessOutcome, mapProcessFailure } from './client-errors.js';
import { cleanupChild, closeChildInput, settleChild } from './client-io.js';
import { TrackedSources, type SourceObserver } from './client-sources.js';
import { queryMetadata, validateExecutable, type MetadataQuery } from './client-trust.js';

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
        return validateExecutable(path, cancellable, this.metadata);
    }

    public run(
        executablePath: string,
        argv: readonly string[],
        externalCancellable: Gio.Cancellable | null,
        input: Uint8Array | null = null,
        mutation = false,
    ): Promise<string> {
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
        const cancelHandler = ClientProcess.connectCancellation(
            externalCancellable,
            validationCancellable,
            state,
            mutation,
        );
        try {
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
            if (cancelHandler !== 0 && externalCancellable !== null) {
                externalCancellable.disconnect(cancelHandler);
            }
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
        const executable = await this.validateBeforeLaunch(
            executablePath,
            validationCancellable,
            deadline,
            state,
        );
        ClientProcess.throwIfStopped(state);
        ClientProcess.startChild(state, executable, argv, input, ioCancellable);
        const { operation } = state;
        if (operation === undefined) {
            throw new Error('Extstream subprocess operation did not start.');
        }
        operation.then(
            () => {
                this.release(owner);
            },
            () => {
                this.release(owner);
            },
        );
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
            Gio.SubprocessFlags.STDOUT_PIPE |
                Gio.SubprocessFlags.STDERR_PIPE |
                (input === null ? Gio.SubprocessFlags.NONE : Gio.SubprocessFlags.STDIN_PIPE),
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
        state.operation.then(
            () => {
                this.release(owner);
            },
            () => {
                this.release(owner);
            },
        );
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
        if (!mutation && (state.cancelled || state.timedOut)) {
            await this.trackedSources.settleGrace(state.operation, state.sources);
        }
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
                state.child?.force_exit();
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
                    state.child.force_exit();
                } else if (state.child !== undefined && input !== null) {
                    closeChildInput(state.child);
                }
                resolve();
            });
        });
    }

    private async validateBeforeLaunch(
        path: string,
        cancellable: Gio.Cancellable,
        deadline: Promise<void>,
        state: ProcessState,
    ): Promise<string> {
        const result = await Promise.race([
            validateExecutable(path, cancellable, this.metadata).then((value) => ({ value })),
            deadline.then(() => ({ timedOut: true as const })),
        ]);
        if ('timedOut' in result) {
            throw new Error('deadline');
        }
        ClientProcess.throwIfStopped(state);
        return result.value;
    }

    private static throwIfStopped(state: ProcessState): void {
        if (state.cancelled) {
            throw new Error('cancelled');
        }
        if (state.timedOut) {
            throw new Error('deadline');
        }
    }

    private release(owner: object): void {
        if (this.activeOwner === owner) {
            this.activeOwner = null;
        }
    }
}
