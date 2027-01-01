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

// The app's version is the workspace's, in the Cargo.toml at the root of the
// repository. Tauri hands one over (tauri.properties) only when tauri.conf.json
// states it, and there it is left out so that it is written down once.
val (versionMajor, versionMinor, versionPatch) =
    Regex("""(?m)^version\s*=\s*"(\d+)\.(\d+)\.(\d+)""")
        .find(providers.fileContents(rootProject.layout.projectDirectory.file("../../../Cargo.toml")).asText.get())
        ?.destructured
        ?: error("The workspace Cargo.toml states no version.")

android {
    compileSdk = 37
    namespace = "app.soffy"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "app.soffy"
        minSdk = 24
        targetSdk = 37
        // Tauri's own numbering: 1.2.3 becomes 1002003.
        versionCode = tauriProperties.getProperty("tauri.android.versionCode")?.toInt()
            ?: (versionMajor.toInt() * 1_000_000 + versionMinor.toInt() * 1_000 + versionPatch.toInt())
        versionName = tauriProperties.getProperty("tauri.android.versionName")
            ?: "$versionMajor.$versionMinor.$versionPatch"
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
            optimization {
               enable = true
            }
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
    // Google's account sheet and the access tokens for sync (GoogleSignInPlugin.kt).
    implementation("com.google.android.gms:play-services-auth:22.0.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))
