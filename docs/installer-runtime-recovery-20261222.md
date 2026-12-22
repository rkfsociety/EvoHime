# Installer and listener-runtime recovery investigation (2026-12-22)

## Verified public artifacts

- Installer `installer-v0.0.000074` published 21:42:08 UTC, `EvoHime-Setup.exe` 118991334 bytes, downloaded SHA-256 `68c85e55ffca281640d412b97ece7d84661479c9efc08c3e0813024d9bda865e` matching GitHub metadata and the installer manifest. Stable `installer` alias EXE was independently downloaded and hashes match exactly; alias JSON SHA-256 `80566e4a30bda909752e677825bea77af55e82726b70fd7ac4316fa08ef9c69f` also matches release metadata. The versioned JSON identifies updater 0.0.0169 and commit 9493f340b6a11523a2a237e583f049047f532df3.
- Updater `module-updater-v0.0.0169/updater.zip` 168419701 bytes, downloaded SHA-256 `05095733a612d39c33e5e6c86e54f4c0e38532b511f87d554a4c4831505892e5` matches its manifest.
- The actual setup was extracted without executing it. Embedded worker SHA-256 `474f994fd3585adcdb2e53a22652fb72fbb7288310a1c53b02855a5ec3b8701e` and ASAR `a2dc88ef5923723ba141ff54386992300b16db7c28e2c4d0735ef3e812dd7162` are byte-for-byte identical to v169 package contents. The worker contains the new recoverable-runtime diagnostic; the previous fatal error text is absent.
- Listener runtime v47 JSON SHA-256 advertised by release: `3400dc45cfa429bce4c71c704408ee57ee16a8589e222300d723a628db3787da`. Previous investigation established the remote JSON has module property and the legacy locally serialized shape did not.

- Compatibility alias independently downloaded at time of audit, SHA-256 `14a758e61cf2d25144c5f002e0fa9d25be8e03fe640fb3bc2d9cdaafbd7a5f8c`, 19532 bytes. Updater requirement and current component both `0.0.0169`, update_first=true; component SHA matches the released updater ZIP. The mutable compatibility alias was republished during the audit, hence the earlier asset metadata digest differed.

## Remaining failure paths

The actual affected user process was not observed. Thus the exact old worker the user ran is not proven. The v74 installer contents are not the defective worker. Cached/old installers, other installed locations, retained fallback, pending bootstrap, or a stale compatible set can present older code. The web installer marker alone is not a trusted executing version. A fresh updater bootstrap intentionally lacks full component inventory and its package must be materialized, but a stale compatibility release must never install an OLDER worker. The router previously exposed the new installer before updated compatibility publication; order is now reversed. New detached scripts check the current source bytes and their own marker ownership before replacing the worker.

## Tests

Windows CI now installs the actual built Inno artifact, compares installed worker and ASAR bytes to package input, runs a real remote check, uninstalls preserving a dummy user sentinel, reinstalls with legacy runtime JSON, and applies the isolated published runtime transaction, verifying every runtime hash. Other module inventory is seeded from the compatible manifest for the targeted recovery test; this is explicitly NOT a full native module installation or live application launch. Local Linux artifact inspection was performed; no Windows installation or regression test execution occurred locally. CI results must be recorded separately and must not be presumed successful.

## Installer-owned cleanup

See [cleanup lifecycle](../installer/cleanup-runtime.md). The actual installer uses the same path-validated helper for repair and uninstall, closes owned processes and registrations, removes disposable modules and stale update state, and preserves chats, keys, settings and memory by default. Windows CI executes the new cleanup regression script before smoke installation. User-side reinstall verification remains pending.
