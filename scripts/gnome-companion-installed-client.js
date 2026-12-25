// CI-only installed-client driver for the Companion D2 native phase. It is not
// shipped and it is not the production companion. gnome-scenario-setup.sh renders
// the two placeholders below to absolute file URIs of the INSTALLED companion
// config.js and client.js, then runs one gjs process per phase:
//   before: the predecessor config, read through the real client before cleanup
//   stale:  the same config after the predecessor keg is removed; the client must
//           refuse with its missing-executable diagnosis and must not fall back
//   fresh:  the refreshed config after explicit setup; the client reads again
// Arguments: <phase> <absolute expected executable path>. The driver prints one
// JSON object (sources and pending, as the client validated them) for before and
// fresh. Stdout is written only with print (one line per phase, no console prefix);
// failures go to stderr with printerr. It exercises only the installed client, not
// GTK preferences or Shell notifications, which have their own phases.
import System from 'system';
import {executablePath} from '__CANONICAL_CONFIG_URI__';
import {readView} from '__CANONICAL_CLIENT_URI__';

function check(condition, message) {
    if (!condition) throw new Error(message);
}

async function main() {
    const [phase, expected] = ARGV;
    check(['before', 'stale', 'fresh'].includes(phase), `Unknown phase: ${phase}`);
    check(typeof expected === 'string' && expected.startsWith('/'), 'Expected executable must be an absolute path');
    check(executablePath === expected, `Installed config names ${executablePath}, expected ${expected}`);
    if (phase === 'stale') {
        let message = null;
        try {
            await readView(executablePath, 'sources');
        } catch (error) {
            message = String(error.message ?? error);
        }
        check(message !== null, 'Stale installed client read unexpectedly succeeded');
        check(message.includes('missing or inaccessible'), `Stale installed client gave an unexpected refusal: ${message}`);
        print(`Stale installed client refused: ${message}`);
        return;
    }
    const sources = await readView(executablePath, 'sources');
    const pending = await readView(executablePath, 'pending');
    print(JSON.stringify({sources, pending}));
}

try {
    await main();
    System.exit(0);
} catch (error) {
    printerr(`Installed client driver failed: ${error.message ?? error}`);
    System.exit(1);
}
