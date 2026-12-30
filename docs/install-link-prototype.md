# Click-to-install link prototype

Status: test-only prototype. Extstream does not register `extstream:` links, ship
the standalone entry module, or publish the HTTPS bridge. The parser and
desktop-entry checks run in the existing GNOME 51 guest job. Actual GIO handler
dispatch, browser behavior, handler lifecycle and standalone-window acceptance
remain unverified until the GNOME guest runs. Unit coverage exercises the
GIO desktop command and exact one-URI argv. The guest fixture opens the mapped
standalone application, checks a second-link refusal, keeps state unchanged on
close, and independently launches canonical preferences. The shared GTK scenario
applies the deterministic notify fixture only after an explicit mode choice.

## Prototype contract

The accepted source URI is exactly
`extstream://install/github/OWNER/REPOSITORY`. It is capped at 512 characters.
Owner and repository casing is deliberately normalized to lowercase before
constructing the public GitHub URL; the lowercase form is the canonical review
target. The names must pass the companion's existing repository validator. The
parser rejects authority userinfo, ports, query strings, fragments, escapes,
whitespace, traversal, extra path components and option-like suffixes. A rejected URI is not passed to the CLI.
The desktop entry generator uses one `%u` argument and requires a canonical
absolute launcher path. Paths with spaces are supported; control characters,
field-code markers, quotes, backslashes, dollar signs and backticks are refused.
Tests use no handler registration outside the isolated guest.

The native module creates an on-demand Adw application and reuses the shared
GTK preferences controller, opening its Add page with the validated repository
prefilled. It never applies an install from link dispatch. The same explicit
release review, mode choice and Add action remain in place. A second open while
the window is active is refused visibly rather than replacing the current
target. Closing the window releases the application. This prototype has no
verified absolute Extstream CLI command that starts the GJS module, so the
desktop entry is not yet an installable production registration.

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

No Pages site or bridge is published by this change. A future page must display
the repository as text using DOM `textContent`, validate the `OWNER/REPOSITORY`
shape, and expose a user-initiated anchor to the encoded `extstream:` URI. It
must not infer handler installation, launch automatically, fetch a download,
redirect, send telemetry or insert repository text as HTML. Fallback guidance
must link to Extstream's normal installation and manual install documentation.
The unhosted static example is [`prototype/install/index.html`](../prototype/install/index.html).

## Lifecycle and production acceptance

Production registration belongs in existing explicit setup and recognized
companion refresh/login migration, including Homebrew's stable absolute
launcher and manual archive installs. It must not depend on the timer, add a
post-upgrade command for recognized users, or install integration when no
recognized companion exists. Preserve unknown or modified desktop files and
the user's default-handler preference. `unsetup` may remove only an exact
owned entry. None of this lifecycle is implemented here.

Before production integration, rerun the GNOME 51 guest on the exact final head.
The current fixture covers GIO dispatch into a mapped window, exact launcher argv,
a second-link refusal, unchanged state on close, and canonical preferences opening
while the standalone review is open. The shared GTK scenario covers explicit
notify review and apply with deterministic local CLI fixtures. Browser and portal
behavior remain untested. The guest fixture captures compact, narrow and dark standalone screenshots;
those artifacts still need an exact-head native run. Missing GUI/handler behavior,
stale or mismatched launcher cases, and test-only handler preservation alongside
unrelated associations still need additional evidence. No
production desktop registration or lifecycle changes are included here.
