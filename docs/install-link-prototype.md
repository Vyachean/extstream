# Click-to-install link prototype

Status: native registration and bridge source are implemented. Extstream registers
`extstream:` during explicit setup and recognized companion refresh, and removes
only its exact owned desktop entry during unsetup. The bridge source is in
`install/`; GitHub Pages has not been enabled or published. Runtime browser, portal,
and native GNOME acceptance remains required before claiming those integrations.
Local tests cover the shared URI corpus, parser, bridge construction and GIO
desktop command shape. They do not exercise the production GUI dispatch path.

## Prototype contract

The accepted source URI is exactly
`extstream://install/github/OWNER/REPOSITORY`. It is capped at 512 characters.
Owner and repository casing is deliberately normalized to lowercase before
constructing the public GitHub URL; the lowercase form is the canonical review
target. The names must pass the companion's existing repository validator. The
parser rejects authority userinfo, ports, query strings, fragments, escapes,
whitespace, traversal, extra path components and option-like suffixes. A rejected URI is not passed to the CLI.
The desktop entry generator uses one `%u` argument and requires a canonical
absolute launcher path made from plain path characters; control characters,
spaces, field-code markers and shell metacharacters are refused.
Tests use no handler registration outside the isolated guest.

The native module creates an on-demand Adw application and reuses the shared
GTK preferences controller, opening its Add page with the validated repository
prefilled. It never applies an install from link dispatch. The same explicit
release review, mode choice and Add action remain in place. A second open while
the window is active is refused visibly rather than replacing the current
target. Closing the window releases the application. The production CLI validates
the raw URI, verifies the running package and receipt-recognized companion tree,
then invokes `/usr/bin/gjs` with the exact installed entrypoint and URI arguments.

## Entry-point decision

GNOME Shell's `OpenExtensionPrefs` options expose modal presentation, not an
argument channel. The preferences API also controls one preferences dialog per
extension. A source URL cannot be reliably delivered to a dialog that is
already open without adding a separate mailbox or patching Shell behavior. The
bounded prototype therefore uses an on-demand GTK4/libadwaita application
window and leaves canonical prefs behavior intact. The canonical Shell preferences
class is a thin adapter over the shared GTK controller. The standalone module
validates its raw single URI argument before GApplication constructs GFiles. The
GNOME guest is wired to launch a local trusted desktop entry through GIO and check
the mapped window and launcher arguments. Browser and portal behavior remain separate evidence and are not claimed by that test.

## GitHub README bridge

The intended publisher link is an ordinary HTTPS URL so GitHub Markdown can
display it, for example:

```text
https://vyachean.github.io/extstream/install/?repo=OWNER/REPOSITORY
```

No Pages site or bridge is published by this change. The source page displays
the repository as text using DOM `textContent`, validates the `OWNER/REPOSITORY`
shape, and exposes a user-initiated anchor to the `extstream:` URI. It
must not infer handler installation, launch automatically, fetch a download,
redirect, send telemetry or insert repository text as HTML. Fallback guidance
must link to Extstream's normal installation and manual install documentation.
The static HTTPS source is [`install/index.html`](../install/index.html).

## Lifecycle and production acceptance

Production registration belongs in existing explicit setup and recognized
companion refresh/login migration, including Homebrew's stable absolute
launcher and manual archive installs. It must not depend on the timer, add a
post-upgrade command for recognized users, or install integration when no
recognized companion exists. Preserve unknown or modified desktop files and
the user's default-handler preference. `unsetup` may remove only an exact
owned entry. The desktop entry is not made the default scheme handler; browser/GIO
chooser behavior still needs isolated GNOME and Firefox portal evidence.
Setup, recognized refresh and exact-owned unsetup regenerate only the
`$XDG_DATA_HOME/applications` MIME cache with the trusted system
`update-desktop-database` utility. Cache failure is reported as degraded
install-link integration and does not interrupt companion or scheduler work;
install `desktop-file-utils` or repair its trusted executable, then retry
`extstream refresh-companion`. Extstream never edits `mimeapps.list` or selects
a default handler.

The exact-head GNOME 51 guest still needs to verify production desktop-entry
discovery, real CLI dispatch, mapped review state, cancellation and second-link
refusal, explicit notify apply, normal close, concurrent canonical preferences,
and compact/narrow/dark screenshots. The current unit and script tests do not
establish those runtime behaviors. Clean-profile Firefox and Flatpak portal
behavior also need a trusted local HTTPS fixture. Stale/tampered launcher paths,
collision/retry behavior and exact-owned unsetup need native lifecycle evidence.

The Firefox 162.0.2 / GNOME 51 browser fallback fixture treats a silent refusal
as valid only for the Firefox behavior where the chrome
`nsIExternalProtocolService.externalProtocolHandlerExists("extstream")` reports
exactly `false`: Firefox can block the unknown protocol before showing any
chooser. The fixture independently requires GIO absence, one returned real
WebDriver pointer click from the foreground exact HTTPS page, no Extstream
process or D-Bus owner, and the same visible page with its copy command and
instructions after bounded observation. A visible chooser must be canceled;
a verified Firefox protocol error may return with ordinary Back. True, null,
unknown, missing or mismatched observations fail. This describes the tested
Firefox/GNOME fallback contract and does not claim that other browser versions
or portals produce the same UI.
