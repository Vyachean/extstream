# Click-to-install link prototype

Status: test-only prototype. Extstream does not register `extstream:` links, ship
the standalone entry module, or publish the HTTPS bridge. The parser and
desktop-entry checks run in the existing GNOME 51 guest job. Actual GIO handler
dispatch, browser behavior, handler lifecycle and standalone-window acceptance
remain unverified. The existing GTK scenario exercises the shared preferences
review from a parsed link and applies the deterministic notify fixture only
after an explicit mode choice.

## Prototype contract

The accepted source URI is exactly
`extstream://install/OWNER/REPOSITORY`. It is capped at 512 characters and
must contain canonical lowercase GitHub owner and repository names accepted by
the companion's existing repository validator. It rejects authority userinfo,
ports, query strings, fragments, escapes, whitespace, traversal, extra path
components and option-like suffixes. A rejected URI is not passed to the CLI.
The desktop entry generator uses one `%u` argument and requires a canonical
absolute launcher path with no line break or Desktop Entry field-code marker.
Tests use no handler registration outside the isolated guest.

The native module creates an on-demand Adw application and reuses the existing
Extstream preferences class, opening its Add page with the validated repository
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
window and leaves canonical prefs behavior intact. This is a source/API design
decision; the existing GNOME 51 test job has not yet launched this standalone
module through GIO or tested a real browser click.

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

Before production integration, the selected path needs a final GNOME 51 guest
fixture that registers a private desktop entry and uses GIO/`xdg-open` to
dispatch a URI into a mapped standalone window. It must cover repeated dispatch
with prefs already open, multiple links, cancel, successful review and explicit
apply against deterministic local CLI fixtures, and prove no state change
before apply. Also test malformed links, missing GUI/handler, untrusted or
mismatched launcher, stale version, canceled and concurrent review, registry
and extension tree outcomes, and normal restart semantics. Add desktop-entry
lifecycle fixtures for explicit setup, migration, refresh, custom-file
preservation and owned-file removal. Capture compact review screenshots plus
narrow and dark variants. Report GIO, browser and portal proof separately; a
GIO test is not browser proof. Do not add production registration until those
gates and the approved static HTTPS publishing method are available.
