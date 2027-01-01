export type JsonRecord = Record<string, unknown> & {
    readonly action?: unknown;
    readonly asset_id?: unknown;
    readonly asset_name?: unknown;
    readonly available_modes?: unknown;
    readonly available_version?: unknown;
    readonly current_mode?: unknown;
    readonly digest?: unknown;
    readonly display_name?: unknown;
    readonly existing_mode?: unknown;
    readonly format?: unknown;
    readonly gnome_major?: unknown;
    readonly has_previous?: unknown;
    readonly installed_tag?: unknown;
    readonly installed_version?: unknown;
    readonly mode?: unknown;
    readonly owner_id?: unknown;
    readonly pending?: unknown;
    readonly release_id?: unknown;
    readonly release_tag?: unknown;
    readonly repository_id?: unknown;
    readonly repository_url?: unknown;
    readonly registered_only?: unknown;
    readonly restrictions?: unknown;
    readonly state?: unknown;
    readonly state_binding?: unknown;
    readonly url?: unknown;
    readonly uuid?: unknown;
    readonly verified_baseline?: unknown;
    readonly version?: unknown;
    readonly warning?: unknown;
};
const UUID_MAX_LENGTH = 255;
const UUID_PART_COUNT = 2;
const OWNER_MAX_LENGTH = 39;
const REPOSITORY_MAX_LENGTH = 100;
const TEXT_MAX_LENGTH = 80;
const U64_MAX = 18_446_744_073_709_551_615n;
const URL_PATTERN = /^https:\/\/github\.com\/(?<owner>[^/]+)\/(?<repository>[^/]+)$/u;
export function reject(message: string): never {
    throw new Error(message);
}
export function validUuid(value: unknown): value is string {
    return (
        typeof value === 'string' &&
        value.length <= UUID_MAX_LENGTH &&
        value.split('@').length === UUID_PART_COUNT &&
        value
            .split('@')
            .every(
                (part) =>
                    part.length > 0 &&
                    part !== '.' &&
                    part !== '..' &&
                    /^[A-Za-z0-9._-]+$/u.test(part),
            )
    );
}
function containsControl(value: string): boolean {
    for (const character of value) {
        if (character <= '\u001F' || (character >= '\u007F' && character <= '\u009F')) {
            return true;
        }
    }
    return false;
}
function isValidOwner(owner: string): boolean {
    return (
        owner.length > 0 &&
        owner.length <= OWNER_MAX_LENGTH &&
        !owner.startsWith('-') &&
        !owner.endsWith('-') &&
        !owner.includes('--') &&
        /^[A-Za-z0-9-]+$/u.test(owner)
    );
}
function isValidRepository(repository: string): boolean {
    return (
        repository.length > 0 &&
        repository.length <= REPOSITORY_MAX_LENGTH &&
        repository !== '.' &&
        repository !== '..' &&
        !repository.toLowerCase().endsWith('.git') &&
        /^[A-Za-z0-9_.-]+$/u.test(repository)
    );
}
export function validUrl(value: unknown): value is string {
    if (typeof value !== 'string') {
        return false;
    }
    const match = URL_PATTERN.exec(value);
    const owner = match?.groups?.['owner'];
    const repository = match?.groups?.['repository'];
    return (
        owner !== undefined &&
        repository !== undefined &&
        value === value.toLowerCase() &&
        !containsControl(value) &&
        isValidOwner(owner) &&
        isValidRepository(repository)
    );
}
export function validMode(value: unknown): value is 'notify' | 'auto' {
    return value === 'notify' || value === 'auto';
}
export function validId(value: unknown): value is string {
    return (
        typeof value === 'string' &&
        /^(?<canonical>0|[1-9][0-9]*)$/u.test(value) &&
        BigInt(value) > 0n &&
        BigInt(value) <= U64_MAX
    );
}
class JsonScanner {
    private index = 0;
    private readonly text: string;
    public constructor(text: string) {
        this.text = text;
    }
    public run(): void {
        this.parseValue();
        this.skipWhitespace();
        if (this.index !== this.text.length) {
            reject('Extstream returned malformed JSON.');
        }
    }
    private skipWhitespace(): void {
        while (/\s/u.test(this.text[this.index] ?? '') && this.index < this.text.length) {
            this.index += 1;
        }
    }
    private readString(): string {
        const start = this.index;
        this.index += 1;
        while (this.index < this.text.length) {
            const current = this.text[this.index];
            if (current === '\\') {
                this.index += 2;
            } else if (current === '"') {
                this.index += 1;
                const parsed: unknown = JSON.parse(this.text.slice(start, this.index));
                if (typeof parsed === 'string') {
                    return parsed;
                }
                reject('Extstream returned malformed JSON.');
            } else {
                this.index += 1;
            }
        }
        return reject('Extstream returned malformed JSON.');
    }
    private parseValue(): void {
        this.skipWhitespace();
        const current = this.text[this.index];
        if (current === '{') {
            this.parseObject();
        } else if (current === '[') {
            this.parseArray();
        } else if (current === '"') {
            this.readString();
        } else {
            this.parsePrimitive();
        }
    }
    private parseObject(): void {
        this.index += 1;
        this.skipWhitespace();
        const keys = new Set<string>();
        if (this.take('}')) {
            return;
        }
        while (this.index < this.text.length) {
            this.skipWhitespace();
            if (this.text[this.index] !== '"') {
                reject('Extstream returned malformed JSON.');
            }
            const key = this.readString();
            if (keys.has(key)) {
                reject('Extstream returned duplicate JSON fields.');
            }
            keys.add(key);
            this.skipWhitespace();
            if (!this.take(':')) {
                reject('Extstream returned malformed JSON.');
            }
            this.parseValue();
            this.skipWhitespace();
            if (this.take('}')) {
                return;
            }
            if (!this.take(',')) {
                reject('Extstream returned malformed JSON.');
            }
        }
        reject('Extstream returned malformed JSON.');
    }
    private parseArray(): void {
        this.index += 1;
        this.skipWhitespace();
        if (this.take(']')) {
            return;
        }
        while (this.index < this.text.length) {
            this.parseValue();
            this.skipWhitespace();
            if (this.take(']')) {
                return;
            }
            if (!this.take(',')) {
                reject('Extstream returned malformed JSON.');
            }
        }
        reject('Extstream returned malformed JSON.');
    }
    private parsePrimitive(): void {
        const start = this.index;
        while (this.index < this.text.length && !/[\s,}\]]/u.test(this.text[this.index] ?? '')) {
            this.index += 1;
        }
        if (this.index === start) {
            reject('Extstream returned malformed JSON.');
        }
    }
    private take(character: string): boolean {
        if (this.text[this.index] !== character) {
            return false;
        }
        this.index += 1;
        return true;
    }
}
export function parseJson(raw: string): unknown {
    try {
        new JsonScanner(raw).run();
        return JSON.parse(raw);
    } catch (error: unknown) {
        if (error instanceof Error && error.message.includes('duplicate')) {
            return reject(error.message);
        }
        return reject('Extstream returned malformed JSON.');
    }
}
export function record(value: unknown): JsonRecord | null {
    if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
        const result: JsonRecord = {};
        for (const [key, entry] of Object.entries(value)) {
            Object.defineProperty(result, key, {
                configurable: true,
                enumerable: true,
                value: entry,
                writable: true,
            });
        }
        return result;
    }
    return null;
}
export function exactFields(value: JsonRecord, fields: readonly string[]): boolean {
    return (
        Object.keys(value).length === fields.length &&
        fields.every((field) => Object.hasOwn(value, field))
    );
}
function codePoints(value: string): string[] {
    const points: string[] = [];
    for (const point of value) {
        points.push(point);
    }
    return points;
}
function cleanText(value: string, limit: number): string {
    let output = '';
    for (const character of value) {
        output +=
            character <= '\u001F' || (character >= '\u007F' && character <= '\u009F')
                ? ' '
                : character;
    }
    const characters = codePoints(output);
    return characters.length > limit ? `${characters.slice(0, limit - 1).join('')}…` : output;
}

export function unicodePointLength(value: string): number {
    return codePoints(value).length;
}
export function boundedText(value: unknown): string | null {
    if (value === null || value === undefined) {
        return null;
    }
    if (
        typeof value === 'string' ||
        typeof value === 'number' ||
        typeof value === 'boolean' ||
        typeof value === 'bigint'
    ) {
        return cleanText(String(value), TEXT_MAX_LENGTH);
    }
    return cleanText(JSON.stringify(value), TEXT_MAX_LENGTH);
}
