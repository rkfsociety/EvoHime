# Android bootstrap

Independent Android shell. Signed CI releases use android-latest with EvoHime-Android.apk and latest.json. The app reads metadata directly, with GitHub API fallback. CI compares the signing certificate with the previous published APK and verifies uploaded files before removing old Android releases and tags. Windows releases are untouched. Keep signing secrets unchanged. Increment versionCode and versionName together. Versions before 0.0.5 require manual migration to the stable release.
