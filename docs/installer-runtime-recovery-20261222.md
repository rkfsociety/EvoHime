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

## Published installer 75: confirmed evidence (22 December 2026)

- [Windows installer CI](https://github.com/rkfsociety/EvoHime/actions/runs/51190535532) succeeded. The actual built installer was run twice; cleanup regression, default uninstall preserving the test user's sentinel, residual-data reinstall, and separate recovery of a recreated malformed runtime manifest passed. The test did not populate all actual user chats/keys or launch a full live app. No test on the affected user's computer was performed.
- Canonical `installer-v0.0.000075` and legacy `installer` EXEs downloaded independently: 119015627 bytes, SHA-256 `96012346829bfc39eaee465612c7db4387ba932608eb62b7d3a2bdac02f34b75` each; both installer JSON files 405 bytes SHA-256 `f80a145aeedddff8491e63b8c73459a44713d798923d69c277db1936299e3e41`. They identify installer 0.0.000075, updater 0.0.0170 and commit 6d2d7f76.
- Extracted worker SHA-256 `5a351a829f0f10b04103532a9a8fa7a460f1900d121ec421d0a608c655dbaba4`, UI EXE `5a6734c8b9e925bc6199deef97168d5c68e89dd1d1e789a894e5d6b571eec348`, ASAR `a2dc88ef5923723ba141ff54386992300b16db7c28e2c4d0735ef3e812dd7162` byte-identical to independently downloaded updater170 ZIP (SHA-256 `7467a249acf63b70a348bb3ac027cc17a2463163632e5f9f6d3455da649d1297`). Embedded cleanup helper SHA-256 `8c1bb6d9a01e9c1c2501df43fb2cc435c5734a792e96d80cc757a6788b40e366` includes the old relative bootstrap guard.
- [Compatibility workflow](https://github.com/rkfsociety/EvoHime/actions/runs/51190231946) passed. Downloaded compatibility JSON verified 19502 bytes, SHA-256 `313eeb054866cf35fe7a873dea058b40b2459cf0793baf9185a5e12ee2003cf8`; updater min/current 170 and update_first=true. Latest API pointed to v75; old v74 tag and versioned release returned 404, legacy alias remained accessible.

This confirms the published artifact and the defined Windows CI scenario, not the exact old worker or successful recovery on an affected user device.
