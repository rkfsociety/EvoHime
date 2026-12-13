# Android bootstrap

Independent Android shell, not yet connected to Rust Core or shared React UI.
CI builds a debug smoke-test artifact without signing secrets. Do not use it as
the initial installation for production update testing: debug keys are ephemeral.
Configure ANDROID_KEYSTORE_BASE64, ANDROID_STORE_PASSWORD, ANDROID_KEY_ALIAS and
ANDROID_KEY_PASSWORD in GitHub Actions secrets before publishing signed releases.
Keep the same key permanently. Increment versionCode and versionName together for the next release. Updates are checked against public
GitHub Releases with android-v tags; downloads are streamed inside the app, verified against size, SHA-256 when provided, package identity and installed signing certificate, then handed to Android PackageInstaller for user confirmation. No token is embedded.
The Android workflow is independent of the existing Windows module router for
this bootstrap. No native ARM64 code is bundled yet.

CI verifies the signing certificate against the published 0.0.1 APK before publishing a new version.

If the public API fails, the app reads the stable android-update/latest.json release asset, published after the signed APK. The fallback validates version, size and SHA-256; no credentials are embedded.
