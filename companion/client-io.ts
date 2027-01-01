import type Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import { reject } from './client-json.js';
import { ClientFailureError, cleanError } from './client-errors.js';

export function isReadKind(kind: unknown): kind is 'sources' | 'pending' {
    return kind === 'sources' || kind === 'pending';
}

declare class TextDecoder {
    public constructor(label?: string, options?: { readonly fatal?: boolean });
    public decode(input?: Uint8Array): string;
}

const KIBIBYTE = 1024;
const OUTPUT_LIMIT_KIBIBYTES = 256;
const OUTPUT_CHUNK_BYTES = 8192;
export const MAX_BYTES = OUTPUT_LIMIT_KIBIBYTES * KIBIBYTE;

interface ReadResult {
    readonly chunks: Uint8Array[];
    readonly size: number;
    readonly overflow: boolean;
}

async function readOneChunk(
    stream: Gio.InputStream,
    cancellable: Gio.Cancellable | null,
): Promise<Uint8Array> {
    const bytes = await new Promise<GLib.Bytes>((resolve, rejectPromise) => {
        stream.read_bytes_async(
            OUTPUT_CHUNK_BYTES,
            GLib.PRIORITY_DEFAULT,
            cancellable,
            (source, result) => {
                try {
                    if (source === null) {
                        throw new Error('Subprocess read callback has no source.');
                    }
                    resolve(source.read_bytes_finish(result));
                } catch (error: unknown) {
                    rejectPromise(error instanceof Error ? error : new Error(String(error)));
                }
            },
        );
    });
    const data = bytes.get_data();
    if (data === null) {
        reject('Extstream returned unreadable output bytes.');
    }
    return new Uint8Array(data);
}

async function readChunks(
    stream: Gio.InputStream,
    cancellable: Gio.Cancellable | null,
): Promise<ReadResult> {
    const chunks: Uint8Array[] = [];
    let size = 0;
    let overflow = false;
    for (;;) {
        const data = await readOneChunk(stream, cancellable);
        if (data.length === 0) {
            return { chunks, overflow, size };
        }
        const remaining = MAX_BYTES - size;
        const retained = Math.min(remaining, data.length);
        if (retained > 0) {
            chunks.push(data.slice(0, retained));
            size += retained;
        }
        if (retained < data.length) {
            overflow = true;
        }
    }
}

export async function readBounded(
    stream: Gio.InputStream,
    cancellable: Gio.Cancellable | null,
): Promise<string> {
    const result = await readChunks(stream, cancellable);
    if (result.overflow) {
        reject('Extstream output exceeded the 256 KiB limit.');
    }
    const { chunks, size } = result;
    const merged = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) {
        merged.set(chunk, offset);
        offset += chunk.length;
    }
    return new TextDecoder('utf-8', { fatal: true }).decode(merged);
}

export async function writeInput(stream: Gio.OutputStream, input: Uint8Array): Promise<void> {
    try {
        await new Promise<void>((resolve, rejectPromise) => {
            stream.write_all_async(input, GLib.PRIORITY_DEFAULT, null, (source, result) => {
                try {
                    if (source === null) {
                        throw new Error('Subprocess write callback has no source.');
                    }
                    source.write_all_finish(result);
                    resolve();
                } catch (error: unknown) {
                    rejectPromise(error instanceof Error ? error : new Error(String(error)));
                }
            });
        });
    } finally {
        try {
            stream.close(null);
        } catch {
            // Closing a failed or already-closed stdin pipe is cleanup only.
        }
    }
}

export function waitForChild(child: Gio.Subprocess): Promise<void> {
    return new Promise((resolve, rejectPromise) => {
        child.wait_async(null, (source, result) => {
            try {
                if (source === null) {
                    throw new Error('Subprocess wait callback has no source.');
                }
                source.wait_finish(result);
                resolve();
            } catch (error: unknown) {
                rejectPromise(error instanceof Error ? error : new Error(String(error)));
            }
        });
    });
}

function childResult(
    child: Gio.Subprocess,
    writeResult: PromiseSettledResult<void>,
    stdoutResult: PromiseSettledResult<string>,
    stderrResult: PromiseSettledResult<string>,
    waitResult: PromiseSettledResult<void>,
): string {
    const stderr = stderrResult.status === 'fulfilled' ? stderrResult.value : '';
    if (waitResult.status === 'fulfilled' && !child.get_successful()) {
        const diagnosis = cleanError(stderr);
        throw new ClientFailureError(diagnosis || 'Extstream command failed.', {
            definitiveCliDiagnosis: diagnosis.length > 0,
        });
    }
    for (const result of [writeResult, stdoutResult, stderrResult, waitResult]) {
        if (result.status === 'rejected') {
            throw result.reason;
        }
    }
    if (stdoutResult.status === 'rejected') {
        throw stdoutResult.reason;
    }
    return stdoutResult.value;
}

function closeStream(stream: Gio.OutputStream): void {
    try {
        stream.close(null);
    } catch {
        // Pipe closure is best effort after cancellation or timeout.
    }
}

export async function settleChild(
    child: Gio.Subprocess,
    stdout: Gio.InputStream,
    stderr: Gio.InputStream,
    stdin: Gio.OutputStream | undefined,
    input: Uint8Array | null,
    cancellable: Gio.Cancellable | null,
): Promise<string> {
    const stdoutPromise = readBounded(stdout, cancellable);
    const stderrPromise = readBounded(stderr, cancellable);
    const waitPromise = waitForChild(child);
    const writePromise =
        input !== null && stdin !== undefined ? writeInput(stdin, input) : Promise.resolve();
    const [writeResult, stdoutResult, stderrResult, waitResult] = await Promise.allSettled([
        writePromise,
        stdoutPromise,
        stderrPromise,
        waitPromise,
    ]);
    return childResult(child, writeResult, stdoutResult, stderrResult, waitResult);
}

export async function cleanupChild(
    child: Gio.Subprocess,
    stdout: Gio.InputStream | undefined,
    stderr: Gio.InputStream | undefined,
    stdin: Gio.OutputStream | undefined,
    cancellable: Gio.Cancellable | null,
    mutation: boolean,
): Promise<string> {
    if (mutation && stdin !== undefined) {
        closeStream(stdin);
    }
    if (!mutation) {
        try {
            child.force_exit();
        } catch {
            // Cleanup still drains pipes and waits if the child cannot be signalled.
        }
    }
    const cleanup = [
        stdout === undefined ? Promise.resolve('') : readBounded(stdout, cancellable),
        stderr === undefined ? Promise.resolve('') : readBounded(stderr, cancellable),
        waitForChild(child),
    ];
    await Promise.allSettled(cleanup);
    return '';
}

export function closeChildInput(child: Gio.Subprocess): void {
    const stream = child.get_stdin_pipe();
    if (stream !== null) {
        closeStream(stream);
    }
}
