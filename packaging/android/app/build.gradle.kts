// Shell: MainActivity (NativeActivity) loads libgnobbi.so; a few Java classes handle FCM and notifications. The .so is the cargo-ndk output in artifacts/android/jniLibs/<abi>/ (see build-apk.sh).
plugins {
    id("com.android.application")
}

// google-services.json is not in the repo (PA-1): without it the build still compiles, Firebase just has no config.
if (file("google-services.json").exists()) apply(plugin = "com.google.gms.google-services")

val nativeLibs = rootDir.resolve("../../artifacts/android/jniLibs")
val libcxxDir = layout.buildDirectory.get().asFile.resolve("libcxx")

android {
    namespace = "net.meskatech.gnobbi"
    compileSdk = 36
    defaultConfig {
        applicationId = "net.meskatech.gnobbi"
        minSdk = 26
        targetSdk = 36
        // tools/android-build.sh passes the real values: code = git rev-list --count (same build number as iOS), name = workspace version.
        versionCode = (findProperty("gnobbiVersionCode") as String?)?.toInt() ?: 1
        versionName = (findProperty("gnobbiVersionName") as String?) ?: "0.3"
        ndk { abiFilters += listOf("arm64-v8a") }
    }
    // Same application id (and signing key) for both: `play` goes to the Play Store and has no updater; `direct` is the GitHub APK,
    // which updates itself (src/direct adds REQUEST_INSTALL_PACKAGES, the only difference in the manifest).
    flavorDimensions += "dist"
    productFlavors {
        create("play") {
            dimension = "dist"
            buildConfigField("boolean", "SELF_UPDATE", "false")
        }
        create("direct") {
            dimension = "dist"
            buildConfigField("boolean", "SELF_UPDATE", "true")
        }
    }
    buildFeatures.buildConfig = true
    // Optional: sign bundlePlayRelease / assembleDirectRelease here when the upload key is given by env (path, password file, alias), never from the repo.
    // The standard flow leaves the AAB unsigned and tools/android-build.sh signs it on the Mac, so the key never reaches the CT.
    System.getenv("GNOBBI_UPLOAD_STORE")?.let { store ->
        signingConfigs.create("upload") {
            storeFile = file(store)
            storePassword = file(System.getenv("GNOBBI_UPLOAD_PASS_FILE")).readText().trim()
            keyAlias = System.getenv("GNOBBI_UPLOAD_ALIAS") ?: "gnobbi-upload"
        }
        buildTypes.getByName("release").signingConfig = signingConfigs["upload"]
    }
    testOptions.unitTests.isIncludeAndroidResources = true
    sourceSets["main"].jniLibs.srcDir(nativeLibs)
    sourceSets["main"].jniLibs.srcDir(libcxxDir)
}

// whisper-rs-sys (stt-whisper) links c++_shared, which cargo-ndk does not copy: without it the app dies at launch with UnsatisfiedLinkError.
// Per ABI, if libgnobbi.so lists libc++_shared.so as a dependency, ship the one from the NDK in use. Without stt-whisper nothing is added.
val stageLibcxx = tasks.register("stageLibcxx") {
    inputs.dir(nativeLibs).optional()
    outputs.dir(libcxxDir)
    doLast {
        libcxxDir.deleteRecursively()
        val triples = mapOf("arm64-v8a" to "aarch64-linux-android", "armeabi-v7a" to "arm-linux-androideabi", "x86_64" to "x86_64-linux-android", "x86" to "i686-linux-android")
        val needle = "libc++_shared.so".toByteArray()
        for ((abi, triple) in triples) {
            val so = nativeLibs.resolve("$abi/libgnobbi.so")
            if (!so.isFile || String(so.readBytes(), Charsets.ISO_8859_1).indexOf(String(needle, Charsets.ISO_8859_1)) < 0) continue
            val ndk = checkNotNull(System.getenv("ANDROID_NDK_HOME")) { "ANDROID_NDK_HOME not set: needed to bundle libc++_shared.so" }
            val lib = file(ndk).resolve("toolchains/llvm/prebuilt").listFiles().orEmpty()
                .map { it.resolve("sysroot/usr/lib/$triple/libc++_shared.so") }.firstOrNull { it.isFile }
            checkNotNull(lib) { "libc++_shared.so for $abi not found under $ndk" }
            lib.copyTo(libcxxDir.resolve("$abi/libc++_shared.so"), overwrite = true)
        }
    }
}
tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }.configureEach { dependsOn(stageLibcxx) }

// An APK without the .so installs fine and then dies at launch: fail the build instead.
tasks.matching { it.name == "preBuild" }.configureEach {
    doFirst { check(nativeLibs.resolve("arm64-v8a/libgnobbi.so").isFile) { "missing $nativeLibs/arm64-v8a/libgnobbi.so: build it with cargo-ndk first (see packaging/android/build-apk.sh)" } }
}

// Voice calls, off in every released package: -PgnobbiWebrtc=<packaging/fetch-libwebrtc.sh android-arm64-release>, with a
// libgnobbi.so built with the `calls` feature. Adds libwebrtc's classes, CallService, the ringing of incoming calls and their permissions;
// nothing without it.
(findProperty("gnobbiWebrtc") as String?)?.let { webrtc ->
    android.sourceSets["main"].java.srcDir("src/calls/java")
    android.sourceSets["main"].res.srcDir("src/calls/res")
    android.sourceSets["test"].java.srcDir("src/calls/test")
    androidComponents.onVariants { it.sources.manifests.addStaticManifestFile("src/calls/AndroidManifest.xml") }
    dependencies.add("implementation", files("$webrtc/libwebrtc.jar"))
} ?: android.sourceSets["main"].java.srcDir("src/nocalls/java")

dependencies {
    implementation(platform("com.google.firebase:firebase-bom:35.3.0"))
    implementation("com.google.firebase:firebase-messaging")
    implementation("androidx.core:core:1.15.0") // FileProvider for «Share», ShortcutManagerCompat for the Direct Share tiles
    implementation("androidx.sharetarget:sharetarget:1.2.0") // Direct Share before Android 10
    // UnifiedPush (distributors such as ntfy) only in the GitHub APK: the Play build keeps FCM alone.
    "directImplementation"("org.unifiedpush.android:connector:3.3.6")
    // play-services-basement 18.8.0 (via firebase) still pulls fragment 1.1.0 / activity 1.0.0: force safe versions.
    constraints {
        implementation("androidx.fragment:fragment:1.8.9") { because("play-services-basement declares 1.1.0") }
        implementation("androidx.activity:activity:1.10.1") { because("fragment 1.1.0 brought 1.0.0") }
    }
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.robolectric:robolectric:4.16")
    testImplementation("androidx.test:core:1.6.1")
}
