#!/usr/bin/env python3
"""Check the shared iPhone/iPad bundle metadata."""
import pathlib
import plistlib
import unittest

HERE = pathlib.Path(__file__).resolve().parent
ORIENTATIONS = {"UIInterfaceOrientationPortrait", "UIInterfaceOrientationPortraitUpsideDown", "UIInterfaceOrientationLandscapeLeft", "UIInterfaceOrientationLandscapeRight"}


class UniversalBundleTest(unittest.TestCase):
    def test_app_metadata(self):
        for name in ("Info.plist", "Info-device.plist"):
            with self.subTest(name=name), (HERE / name).open("rb") as f:
                info = plistlib.load(f)
                self.assertEqual(info["UIDeviceFamily"], [1, 2])
                self.assertEqual(set(info["UISupportedInterfaceOrientations~ipad"]), ORIENTATIONS)
                self.assertIs(info["UIRequiresFullScreen"], False)
                self.assertIsInstance(info["UILaunchScreen"], dict)

    def test_location_and_photo_prompts_are_localized_in_italian_and_english(self):
        for name in ("Info.plist", "Info-device.plist"):
            with self.subTest(name=name), (HERE / name).open("rb") as f:
                info = plistlib.load(f)
                self.assertTrue(info["NSLocationWhenInUseUsageDescription"])
                self.assertTrue(info["NSPhotoLibraryUsageDescription"])
                self.assertIs(info["PHPhotoLibraryPreventAutomaticLimitedAccessAlert"], True)  # else iOS re-asks the limited selection at every launch
                self.assertEqual(set(info["CFBundleLocalizations"]), {"en", "it"})
        for lang in ("en", "it"):
            text = (HERE / f"{lang}.lproj/InfoPlist.strings").read_text(encoding="utf-8")
            for key in ("NSLocationWhenInUseUsageDescription", "NSPhotoLibraryUsageDescription"):
                self.assertRegex(text, rf'(?m)^"{key}" = ".+";$')

    def test_extension_matches_app_families(self):
        for ext in ("nse", "share"):
            with self.subTest(name=ext), (HERE / ext / "Info.plist").open("rb") as f:
                self.assertEqual(plistlib.load(f)["UIDeviceFamily"], [1, 2])

    def test_privacy_manifest_is_packaged_everywhere(self):
        with (HERE.parent / "apple/PrivacyInfo.xcprivacy").open("rb") as f:
            manifest = plistlib.load(f)
        self.assertIs(manifest["NSPrivacyTracking"], False)
        self.assertTrue(all(t["NSPrivacyAccessedAPITypeReasons"] for t in manifest["NSPrivacyAccessedAPITypes"]))
        for script in ("bundle-device.sh", "build-nse.sh", "build-share.sh", "../macos/build-testflight.sh"):
            with self.subTest(name=script):
                self.assertIn("PrivacyInfo.xcprivacy", (HERE / script).read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
