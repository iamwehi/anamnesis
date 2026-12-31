An end-to-end encrypted health record for one person or a family.

> **Before you rely on it:** nobody independent has reviewed the cryptography yet. Anamnesis is a personal log and gives no medical advice. If you lose every device and the recovery file, your data is gone, so make a backup in Settings.

## Desktop

| System | File |
| --- | --- |
| macOS 13 or newer, Apple and Intel | `anamnesis-desktop-{version}-macos-universal.zip` |
| Windows, 64 bit | `anamnesis-desktop-{version}-windows-x86_64.zip` |
| Linux, 64 bit Intel or AMD | `anamnesis-desktop-{version}-linux-x86_64.tar.gz` |
| Linux, 64 bit ARM | `anamnesis-desktop-{version}-linux-arm64.tar.gz` |

Unpack it and start **Anamnesis** (macOS) or `hl-desktop`. Keep `hl`, the command line program, in the same folder. Linux needs glibc 2.39 or newer (such as Ubuntu 24.04) and a system keyring.

The desktop programs are not signed by Apple or Microsoft. macOS refuses the first start: allow it in System Settings, Privacy & Security, **Open Anyway**. Windows shows a warning: choose **More info**, then **Run anyway**.

## Android

`anamnesis-android-{version}.apk`, for Android 10 or newer. Your phone asks you to allow installing apps from your browser or file manager. Pushes are not connected yet.

## Server

```sh
docker pull ghcr.io/iamwehi/anamnesis-server:{version}
```

For amd64 and arm64. How to run it is in [`deploy/README.md`](https://github.com/iamwehi/anamnesis/blob/{version}/deploy/README.md).

`SHA256SUMS` has the checksums of all files.
