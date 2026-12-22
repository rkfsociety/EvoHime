# Windows installation, repair and removal

The web installer installs the bootstrap worker and updater UI. Normal updates
then install the shell, Core, supervisor, Listener and other modules under the
chosen installation directory (default %LOCALAPPDATA%\Programs\EvoHime). User
state resides in %LOCALAPPDATA%\EvoHime, not the installation directory.

## Recovery and privacy

Before setup or uninstall, the installer closes matching EvoHime windows,
stops remaining product processes by their verified executable path (not just
the process name), and checks for a live updater-bootstrap command. A command
still applying or rolling back an update is allowed to finish; setup refuses
to proceed if it does not finish within the bounded wait. The current native
desktop services are ordinary supervisor child processes. If a legacy service
or scheduled task remains, cleanup removes it only when its product name and
configured executable path establish ownership.

Repair and uninstall remove old downloaded binaries, manifests, module
archives, the listener runtime (including its corrupt manifest), update
staging, transaction state and cached fallback updater. A web reinstall
obtains the compatible modules again; an internet connection is required.
Uninstall additionally clears the managed source checkout and update
configuration. Unrecognized files in a custom or installation folder are
left alone, as are custom user-data locations outside the standard root.
Ordinary repair and uninstall preserve chats, preferences, memory, provider
keys, workspaces, diagnostics and unrelated tools. A separate default-No
confirmation in interactive uninstall enables permanent removal of the local
standard user-data directory; silent uninstall always preserves it.

The installer rejects overlapping or ambiguous paths, junctions and symlinks
in cleanup targets. When files cannot safely be removed, it stops instead
of scheduling deletions that could remove freshly installed versions at the
next reboot. Close EvoHime, allow an active transaction to finish, or restart
Windows and retry the official installer.

## Verification

scripts/installer-cleanup.tests.ps1 exercises the cleanup policy on isolated
Windows fixtures, including an independently running same-name executable,
stale worker and listener manifests, fresh and existing installations,
repair, removal, preservation and explicit purge, locked files and junction
escape prevention. It does not substitute for the packaged installer
installation/uninstallation smoke test or verification of actual published
release assets. Record those outcomes separately rather than marking them
complete based on source changes alone.
