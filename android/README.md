# Android bootstrap

Independent Android shell, not yet connected to Rust Core or shared React UI.
CI builds a debug smoke-test artifact without signing secrets. Do not use it as
the initial installation for production update testing: debug keys are ephemeral.
Configure ANDROID_KEYSTORE_BASE64, ANDROID_STORE_PASSWORD, ANDROID_KEY_ALIAS and
ANDROID_KEY_PASSWORD in GitHub Actions secrets before publishing signed releases.
Keep the same key permanently. Increment versionCode and versionName together for the next release. Updates are checked against public
GitHub Releases with android-v tags; downloads open in the browser and Android
handles installation and signature verification. No token is embedded.
The Android workflow is independent of the existing Windows module router for
this bootstrap. No native ARM64 code is bundled yet.

CI verifies the signing certificate against the published 0.0.1 APK before publishing a new version.
