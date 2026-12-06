# Optional background checks

Available in the unreleased development build, not the published v0.1.0 preview. A periodic check compares registered sources with their accepted release baselines. Newer tags are **unverified candidates**, not necessarily compatible updates. No package downloads, activation or automatic installation. The existing manual `extstream check` remains independent of the cursor and notification history.

## Host prerequisites

A Linux host with the supported GNOME release, a systemd user manager, the normal user bus, `/usr/bin/busctl`, a running notification service and trusted user-owned XDG state paths outside extension directories and package workspaces. No distribution-specific package manager or privileged writes are used. Real GNOME timer and notification tests passed in a Fedora VM; other distributions are not individually certified. The regular manual CLI does not require enabling the timer.

## Enable explicitly

The [service](../contrib/systemd/extstream-check.service) and [timer](../contrib/systemd/extstream-check.timer) are ordinary user units. Install the development executable first and identify its stable absolute path with `command -v extstream`. For Homebrew on Linux this is commonly `/home/linuxbrew/.linuxbrew/bin/extstream`; use the actual path on your host. Prefer a stable launcher path that survives upgrades, not a version-specific Cellar path.

Save the two example files into `~/.config/systemd/user/` (or `$XDG_CONFIG_HOME/systemd/user/` if configured). Do not overwrite unrelated existing units or drop-ins. Edit `ExecStart=` in the service if your executable path differs; use an absolute path, quote spaces according to systemd syntax, and escape literal percent characters as `%%`. For unusual paths consult `systemd.service(5)` and `systemd.syntax(7)`. The unit is not installed or enabled by Extstream or Homebrew.

From your normal GNOME user session:

```sh
systemctl --user daemon-reload
systemctl --user enable --now extstream-check.timer
systemctl --user list-timers extstream-check.timer
systemctl --user status extstream-check.timer
```

The default timer starts a lightweight local due-check after user-manager startup and every 30 minutes, with a small randomized delay. Calendar timers can fire after resume if an occurrence was missed during sleep; Extstream only contacts GitHub for sources whose last successful check is at least seven days (168 hours) old, or whose accepted pin changed. No network requests when nothing is due. No wake-up from suspend, persistent catch-up service, network watcher, or lingering is required. Time resolution is approximately 30 minutes plus jitter. Adjust the desired interval to any positive whole number of hours (no policy maximum; unsigned 64-bit input) in a service drop-in:

```ini
[Service]
ExecStart=
ExecStart=/home/linuxbrew/.linuxbrew/bin/extstream background-check --interval-hours 336
```

Use `systemctl --user edit extstream-check.service` and your actual stable absolute executable path. Manual `extstream check` remains independent of the schedule. A batch checks up to ten due sources and uses at most 30 API requests and tries to leave six requests of the observed shared quota untouched. A large registry is checked incrementally; a target interval is not a guarantee. The oneshot service retains its 25-minute hard ceiling. No new daemon or root privileges are needed.

## Check, diagnose, stop

```sh
systemctl --user start extstream-check.service
systemctl --user status extstream-check.service
journalctl --user -u extstream-check.service
systemctl --user disable --now extstream-check.timer
systemctl --user stop extstream-check.service
```

The first start evaluates due sources and runs a batch only if needed. A stopped timer does not stop an already running check; stop the service separately. The user manager must have the same HOME and XDG state/data paths as your normal CLI; verify your environment if sources differ. A notification service must be present on the normal user bus. When unavailable, the cursor still advances but undelivered candidates can be retried when revisited. Service acknowledgement does not prove the notification was displayed or read. Before delivery, retryable state is saved, so an interruption cannot mark an undelivered candidate as complete for the full weekly interval. A crash after delivery and before saving history may cause a duplicate. Shared network failures and quota exhaustion stop the batch and defer further checks for 30 minutes, then exponentially up to six hours. Numeric Retry-After and X-RateLimit-Reset headers can extend that delay (bounded to seven days). Individual non-transient source errors are rechecked after six hours, independently of the desired interval. The next due run resumes with the persisted cursor. No API token is required; shared IP quotas may limit progress. Never put a personal token in the example units or logs.

## Reset or remove

With the timer and service stopped, run `extstream background-reset` to clear the cursor, check timestamps, retry delay and acknowledged notification history. Previously notified candidates may be shown again. The source registry, backup files, extension files and settings remain unchanged. A corrupt, unknown-version or unsafe state file is not silently overwritten; preserve it for inspection before retrying.

To remove scheduling, disable the timer, stop the service, remove only the two unit files and any drop-ins you created for them, then run `systemctl --user daemon-reload`. Optional history reset is separate. Do not remove lock files while a check might be running. Removing a tracked source uses the existing explicit `extstream remove UUID`; background history for missing UUIDs is pruned on a subsequent check. Scheduling never removes extensions or source pins.
