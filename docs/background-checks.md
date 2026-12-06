# Optional background checks

Available in the unreleased development build, not the published v0.1.0 preview. A periodic check compares registered sources with their accepted release baselines. Newer tags are **unverified candidates**, not necessarily compatible updates. No package downloads, activation or automatic installation. The existing manual `extstream check` remains independent of the cursor and notification history.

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

The default timer checks after user-manager startup and then every six hours, with a small randomized delay. It is not a persistent calendar timer; missed checks are not queued when the user manager is stopped. Do not enable lingering just for Extstream. Adjust the timer with `systemctl --user edit extstream-check.timer` if desired, then restart the timer. A six-hour interval is the initial conservative default; shorter intervals can exhaust shared anonymous quotas. The oneshot service has a 25-minute ceiling (the 60-request budget and per-request timeout remain enforced). No new daemon or root privileges are needed.

## Check, diagnose, stop

```sh
systemctl --user start extstream-check.service
systemctl --user status extstream-check.service
journalctl --user -u extstream-check.service
systemctl --user disable --now extstream-check.timer
systemctl --user stop extstream-check.service
```

The first start runs one batch. A stopped timer does not stop an already running check; stop the service separately. The user manager must have the same HOME and XDG state/data paths as your normal CLI; verify your environment if sources differ. A notification service must be present on the normal user bus. When unavailable, the cursor still advances but undelivered candidates can be retried when revisited. Service acknowledgement does not prove the notification was displayed or read. A crash after delivery and before saving history may cause a duplicate. Network failures or quota exhaustion end the batch without repeated requests; the next scheduled run resumes with the persisted cursor. No API token is required; shared IP quotas may limit progress. Never put a personal token in the example units or logs.

## Reset or remove

With the timer and service stopped, run `extstream background-reset` to clear the cursor and acknowledged notification history. Previously notified candidates may be shown again. The source registry, backup files, extension files and settings remain unchanged. A corrupt, unknown-version or unsafe state file is not silently overwritten; preserve it for inspection before retrying.

To remove scheduling, disable the timer, stop the service, remove only the two unit files and any drop-ins you created for them, then run `systemctl --user daemon-reload`. Optional history reset is separate. Do not remove lock files while a check might be running. Removing a tracked source uses the existing explicit `extstream remove UUID`; background history for missing UUIDs is pruned on a subsequent check. Scheduling never removes extensions or source pins.
