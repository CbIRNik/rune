import java.io.File
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val runeVersionName = System.getenv("RUNE_VERSION")?.takeIf { it.isNotBlank() } ?: "0.1.27"
val runeVersionCode = System.getenv("RUNE_VERSION_CODE")?.toIntOrNull() ?: run {
    val core = runeVersionName.substringBefore("-")
    val pre = runeVersionName.substringAfter("-", "")
    val parts = core.split(".")
    val major = parts.getOrNull(0)?.toIntOrNull() ?: 0
    val minor = parts.getOrNull(1)?.toIntOrNull() ?: 1
    val patch = parts.getOrNull(2)?.toIntOrNull() ?: 27
    val preOffset = if (pre.isEmpty()) {
        99
    } else {
        pre.substringAfterLast(".").toIntOrNull()?.coerceIn(1, 98) ?: 1
    }
    (major * 10000 + minor * 100 + patch) * 100 + preOffset
}

android {
    namespace = "dev.rune.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.rune.app"
        minSdk = 26
        targetSdk = 35
        versionCode = runeVersionCode
        versionName = runeVersionName

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    signingConfigs {
        val ksPath = System.getenv("RUNE_ANDROID_KEYSTORE")?.takeIf { it.isNotBlank() }
        if (ksPath != null && File(ksPath).isFile) {
            create("release") {
                storeFile = File(ksPath)
                storeType = "PKCS12"
                storePassword = System.getenv("RUNE_ANDROID_STORE_PASS") ?: ""
                keyAlias = System.getenv("RUNE_ANDROID_KEY_ALIAS") ?: "rune"
                keyPassword = System.getenv("RUNE_ANDROID_KEY_PASS")
                    ?: System.getenv("RUNE_ANDROID_STORE_PASS")
                    ?: ""
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            isShrinkResources = false
            val relSigning = signingConfigs.findByName("release")
            signingConfig = relSigning ?: signingConfigs.getByName("debug")
        }
        debug {
            isDebuggable = true
        }
    }

    compileOptions {
        isCoreLibraryDesugaringEnabled = true
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

dependencies {
    coreLibraryDesugaring("com.android.tools:desugar_jdk_libs_nio:2.1.4")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation("androidx.biometric:biometric:1.1.0")
    implementation("androidx.webkit:webkit:1.12.1")
    implementation("com.github.TeamNewPipe:NewPipeExtractor:v0.27.2")
}
