#!/bin/sh
# The merged manifest of the `play` flavor must not declare REQUEST_INSTALL_PACKAGES (Play policy) nor the UnifiedPush service; the `direct` one must (self-update, UnifiedPush).
# Needs the same environment as a normal build (JDK, ANDROID_HOME, artifacts/android/jniLibs only for the real build, not for this).
set -eu
cd "$(dirname "$0")"
./gradlew --no-daemon -q :app:processPlayReleaseManifest :app:processDirectReleaseManifest
merged() { find app/build/intermediates -path "*/$1/*" -name AndroidManifest.xml | grep -i "merged_manifest" | head -1; }
play=$(merged playRelease); direct=$(merged directRelease)
[ -n "$play" ] && [ -n "$direct" ] || { echo 'merged manifests not found' >&2; exit 1; }
perm=android.permission.REQUEST_INSTALL_PACKAGES
if grep -q "$perm" "$play"; then echo "FAIL: $perm in the play manifest ($play)" >&2; exit 1; fi
grep -q "$perm" "$direct" || { echo "FAIL: $perm missing from the direct manifest ($direct)" >&2; exit 1; }
# UnifiedPush is the GitHub APK's only: the Play manifest must not declare its service.
svc=UnifiedPushService
if grep -q "$svc" "$play"; then echo "FAIL: $svc in the play manifest ($play)" >&2; exit 1; fi
grep -q "$svc" "$direct" || { echo "FAIL: $svc missing from the direct manifest ($direct)" >&2; exit 1; }
# Photos and videos come from the system pickers and a content:// grant: no media storage permission in either manifest (Play policy).
for m in "$play" "$direct"; do if grep -qE 'READ_MEDIA_|READ_EXTERNAL_STORAGE' "$m"; then echo "FAIL: a storage permission in $m" >&2; exit 1; fi; done
echo "ok: play without $perm and $svc, direct with both"
