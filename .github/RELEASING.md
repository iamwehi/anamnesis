# Making a release

1. Set `version` in `Cargo.toml`, run `cargo update --workspace`, and set the defaults of `versionName` and `versionCode` in `apps/android/app/build.gradle.kts`. Look through `RELEASE_NOTES.md`. Merge it.
2. Wait until CI has passed on `main`. The release refuses a commit without that.
3. Tag it, without a `v`: `git tag -m "Anamnesis 0.1.0" 0.1.0 && git push origin 0.1.0`

`workflows/release.yml` builds the desktop apps, signs the Android app, pushes the server image and, when all of that worked, makes the release. If a job failed for a reason outside of the code, run the failed jobs again. A pull request that changes the workflow builds everything and publishes nothing.

The `versionCode` is `major * 10,000,000 + minor * 100,000 + patch * 100 + 99`.

## Android keys

The app is signed the same way as Kelpie, with three keys (APK Signature Scheme v3.2):

| Key | Kind | Signs for |
| --- | --- | --- |
| K0 | RSA-4096 | Android 10 to 16 |
| C1 | RSA-4096 | Android 17 and newer, together with PQC1 |
| PQC1 | ML-DSA-65 | Android 17 and newer, together with C1 |

- The certificates are in `apps/android/signing/`. The private keys are in the secrets `ANDROID_SIGNING_K0`, `ANDROID_SIGNING_C1` and `ANDROID_SIGNING_PQC1`, and with the owner. GitHub never shows a secret again.
- **Keep a copy of the three `.pk8` files offline.** Without them nobody can update the installed apps. Whoever has them can publish updates in our name.
- `apps/android/scripts/signing-keys.sh` made them, once. `apps/android/scripts/sign-apk.sh` signs by hand.

## The image

`ghcr.io/iamwehi/anamnesis-server` can be pulled without an account. `latest` is the newest release.

GitHub sometimes has no Mac for the macOS job and cancels it after 15 minutes. Then run the failed jobs again: what is already built is kept.
