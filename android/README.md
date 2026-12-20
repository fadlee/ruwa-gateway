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

## Notes

- `useLegacyPackaging = true` and `android:extractNativeLibs="true"` are enabled so Android extracts `libruwa.so` to `nativeLibraryDir` where `ProcessBuilder` can execute it.
- SQLite DB and storage files are stored inside `context.filesDir/ruwa/`.
- `ffmpeg` is not bundled yet; media transcoding/VoIP playback require bundling it separately if needed.
