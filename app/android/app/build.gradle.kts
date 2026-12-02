import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Release builds derive the Play version from the app crate; CI overrides both
// values from the release tag. versionCode = major*1_000_000 + minor*1_000 + patch.
val cargoManifest = rootProject.file("../Cargo.toml")
val cargoVersion = Regex("^version\\s*=\\s*\"([^\"]+)\"", RegexOption.MULTILINE)
    .find(cargoManifest.readText())
    ?.groupValues
    ?.get(1)
    ?: "0.0.0"

fun versionCodeOf(name: String): Int {
    val parts = name.substringBefore('-').substringBefore('+').split('.')
    val major = parts.getOrNull(0)?.toIntOrNull() ?: 0
    val minor = parts.getOrNull(1)?.toIntOrNull() ?: 0
    val patch = parts.getOrNull(2)?.toIntOrNull() ?: 0
    return maxOf(1, major * 1_000_000 + minor * 1_000 + patch)
}

val appVersionName = System.getenv("TOLOO_ANDROID_VERSION_NAME") ?: cargoVersion
val appVersionCode = System.getenv("TOLOO_ANDROID_VERSION_CODE")?.toIntOrNull()
    ?: versionCodeOf(appVersionName)

android {
    namespace = "com.irandawn.toloo"
    compileSdk = 35
    buildToolsVersion = "35.0.0"

    defaultConfig {
        applicationId = "com.irandawn.toloo"
        minSdk = 26
        targetSdk = 35
        versionCode = appVersionCode
        versionName = appVersionName
    }

    buildFeatures {
        aidl = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlin {
        compilerOptions {
            jvmTarget.set(JvmTarget.JVM_17)
        }
    }

    val keystorePath: String? = System.getenv("ANDROID_KEYSTORE_PATH")
    if (keystorePath != null) {
        signingConfigs {
            create("release") {
                storeFile = file(keystorePath)
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ANDROID_KEYSTORE_ALIAS")
                keyPassword = storePassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (keystorePath != null) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
    }

    // Emulator smoke builds disable ABI splits so the debug APK is a single
    // universal package containing the x86_64 jniLibs built for testing.
    // Bundle builds disable them too: Play can reject a base module whose APK
    // splitting is enabled. Play handles ABI delivery for the AAB itself.
    val emulatorBuild = !System.getenv("TOLOO_ANDROID_EMULATOR_ABI").isNullOrBlank()
    val bundleBuild = System.getenv("TOLOO_ANDROID_NO_SPLITS") == "1"
    splits {
        abi {
            isEnable = !emulatorBuild && !bundleBuild
            reset()
            include("arm64-v8a", "armeabi-v7a")
            isUniversalApk = true
        }
    }

    sourceSets["main"].res.srcDirs("../../android-res")

    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }
}

dependencies {
    implementation("androidx.core:core-splashscreen:1.0.1")
}
