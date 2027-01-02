// Replaced by setup/package rendering with the trusted canonical executable.
// A source checkout deliberately has no executable configured.
export const executablePath: string | null = null;

export function configuredExecutablePath(): string {
    return executablePath ?? '';
}
