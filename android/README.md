# Ruwa Gateway Android Wrapper

Thin Kotlin + Jetpack Compose control app that bundles the `aarch64-linux-android` binary of `ruwa-gateway` as `libruwa.so` and runs it inside an Android Foreground Service.

## 1. Place the binary

Download `ruwa-gateway_<ver>_android_arm64.zip` from the GitHub Actions `Release` workflow artifact (`binary-android-arm64`), extract `ruwa-gateway`, and copy it to:

```bash
cp ruwa-gateway android/app/src/main/jniLibs/arm64-v8a/libruwa.so
chmod +x android/app/src/main/jniLibs/arm64-v8a/libruwa.so
```

## 2. Build the APK

Open `android/` in Android Studio (AGP 8.7+, JDK 17) and click **Run** or **Build APK(s)**.

From CLI (when Gradle / Android SDK is configured):

```bash
cd android
gradle assembleDebug
```

## 3. Release signing

The `Android APK` workflow builds a release APK signed with one permanent key, so a new version installs over the previous one. Create the key once and keep it **outside the repository**:

```bash
android/create-keystore.sh ~/ruwa-release.p12
base64 -w0 ~/ruwa-release.p12 | gh secret set ANDROID_KEYSTORE_BASE64
gh secret set ANDROID_KEYSTORE_PASSWORD
```

Back up both the `.p12` file and its password. GitHub never shows a secret again, and if the key is lost every user has to uninstall (losing the app's data) before installing the next version. For the same reason, never replace the key.

Raise `versionCode` in `app/build.gradle.kts` for every release; Android refuses to downgrade.

APKs up to `v0.3.0` were signed with temporary keys, so moving from them needs one last uninstall.

To build a signed APK locally, set `ANDROID_KEYSTORE_FILE` (absolute path) and `ANDROID_KEYSTORE_PASSWORD`, then run `gradle assembleRelease`.

## Notes

- `useLegacyPackaging = true` and `android:extractNativeLibs="true"` are enabled so Android extracts `libruwa.so` to `nativeLibraryDir` where `ProcessBuilder` can execute it.
- SQLite DB and storage files are stored inside `context.filesDir/ruwa/`.
- `ffmpeg` is not bundled yet; media transcoding/VoIP playback require bundling it separately if needed.
