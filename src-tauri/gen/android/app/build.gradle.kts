/**
 * Android application module build script for Marcy (`com.marcy.player`).
 *
 * Key build/security contracts:
 * - Cleartext HTTP traffic is disabled by default (`usesCleartextTraffic = "false"`) and
 *   enabled only in `debug` builds for local dev-server connections.
 * - Release signing credentials are loaded from optional `rootProject.file("keystore.properties")`.
 * - A `gradle.taskGraph.whenReady` guard at the bottom blocks `assemble*Release` /
 *   `bundle*Release` unless a valid release keystore exists or `-PallowUnsigned=true` is passed.
 * - Applies `tauri.build.gradle.kts` (generated Tauri dependency/plugin wiring) and links
 *   the Rust workspace via `rust { rootDirRel = "../../../" }`.
 */
import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

android {
    compileSdk = 37
    namespace = "com.marcy.player"
    defaultConfig {
        // Disallow cleartext HTTP in release/default manifests; debug overrides this to "true".
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "com.marcy.player"
        minSdk = 24
        targetSdk = 37
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    signingConfigs {
        // Configure release signing only when keystore.properties exists with all four non-blank keys.
        val keystorePropsFile = rootProject.file("keystore.properties")
        if (keystorePropsFile.exists()) {
            val props = Properties().apply {
                keystorePropsFile.inputStream().use { load(it) }
            }
            val storeFilePath = props.getProperty("storeFile")?.trim()
            val storePass = props.getProperty("storePassword")?.trim()
            val alias = props.getProperty("keyAlias")?.trim()
            val keyPass = props.getProperty("keyPassword")?.trim()
            if (!storeFilePath.isNullOrEmpty()
                && !storePass.isNullOrEmpty()
                && !alias.isNullOrEmpty()
                && !keyPass.isNullOrEmpty()
            ) {
                create("release") {
                    storeFile = rootProject.file(storeFilePath)
                    storePassword = storePass
                    keyAlias = alias
                    keyPassword = keyPass
                }
            }
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            signingConfigs.findByName("release")?.let {
                signingConfig = it
            }
            optimization {
               enable = true
            }
            // Includes proguard-rules.pro (keeps Tauri plugin @Command/@InvokeArg & MediaButtonReceiver).
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))

// Fail-fast release signing guard: prevent accidental unsigned Play/release artifacts
// unless explicitly overridden with `-PallowUnsigned=true`.
gradle.taskGraph.whenReady {
    val allowUnsigned = (project.findProperty("allowUnsigned") as? String)?.toBoolean() == true
    val releaseAppTaskRequested = allTasks.any { task ->
        task.project == project &&
            (task.name.startsWith("assemble") || task.name.startsWith("bundle")) &&
            task.name.endsWith("Release")
    }
    if (releaseAppTaskRequested && !allowUnsigned) {
        val releaseSigning = android.signingConfigs.findByName("release")
        val storeFile = releaseSigning?.storeFile
        if (releaseSigning == null || storeFile == null || !storeFile.isFile) {
            throw org.gradle.api.GradleException(
                "Release build requires valid keystore.properties with non-blank storeFile, storePassword, keyAlias, and keyPassword pointing to an existing keystore (or pass -PallowUnsigned=true to override)."
            )
        }
    }
}
