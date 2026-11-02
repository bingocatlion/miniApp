# FFmpeg in the migrated SDK

GPL FFmpeg builds are **forbidden** in upstream (license report R1).

- Not migrated from Mp: `scripts/build-ffmpeg-libvpx-bundle.sh`, `scripts/check-ffmpeg-libvpx-vp9-bundle.sh`,
  `scripts/docker-ffmpeg-libvpx-build.sh`, `docker/ffmpeg-libvpx/Dockerfile`, and every prebuilt `ffmpeg_lib/` archive.
- Still present but **disabled by default**: the `ffmpeg-linked` Cargo feature (mp-sdk-core / mp-sdk-ffi) and
  the `--ffmpeg-linked` flags in `build-ios.sh`, `build-android.sh`, `build-dart.sh`, `build-production.sh`
  (`FFMPEG_LINKED=false`). They only link an FFmpeg bundle that you supply through `MP_FFMPEG_ROOT`. Do not enable
  them with a GPL build.
- P4 plan: use the platform codecs first (VideoToolbox / MediaCodec / WebCodecs; see `platforms/*/NativeMedia`,
  `nativecompressor`). If a software codec is still needed, use an LGPL-only FFmpeg that is **dynamically** linked
  (`--disable-gpl --disable-nonfree --enable-shared`), with the notices recorded in THIRD_PARTY_NOTICES.md.
