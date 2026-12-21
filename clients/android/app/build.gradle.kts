plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

val minimumAndroid = 29

android {
    namespace = "com.chaozj.rble"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    ndkVersion = "29.0.14206865"
    defaultConfig {
        applicationId = "com.chaozj.rble"
        minSdk = minimumAndroid
        targetSdk = 37
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        versionCode = 18
        versionName = "0.2.0"
        ndk { abiFilters += "arm64-v8a" }
    }
    buildTypes {
        debug { applicationIdSuffix = ".debug" }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Optional, installable local preview with no debug code or test
            // trust. Its package name and key cannot update a public release.
            if (providers.gradleProperty("rbleInternal").orNull == "true") {
                applicationIdSuffix = ".internal"
                versionNameSuffix = "-internal"
                signingConfig = signingConfigs.getByName("debug")
            }
        }
    }
    // Rble targets 64-bit ARM handsets. ChromeOS/x86 emulation is unsupported.
    lint { disable += "ChromeOsAbiSupport" }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }
    listOf("debug","release").forEach { variant ->
        sourceSets.getByName(variant) {
            res.directories.add("build/generated/rust/$variant/res")
            jniLibs.directories.add("build/generated/rust/$variant/libs")
            assets.directories.add("build/generated/rust/$variant/assets")
        }
    }
    packaging.jniLibs.useLegacyPackaging = false
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.core:core-ktx:1.20.0")
    implementation("androidx.media3:media3-transformer:1.11.1")
    implementation("androidx.media3:media3-effect:1.11.1")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    debugImplementation("androidx.compose.ui:ui-tooling")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation(platform("androidx.compose:compose-bom:2026.12.00"))
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
}

// Cargo tracks the workspace, generated protocol and NDK inputs incrementally.
// Invoke it separately per build type so test trust can never enter release.
listOf("debug", "release").forEach { buildType ->
    val name = buildType.replaceFirstChar { it.uppercase() }
    val native = tasks.register<Exec>("build${name}RbleCore") {
        workingDir = rootProject.projectDir
        commandLine("bun", "--no-env-file", "build-core.ts", buildType, minimumAndroid.toString(),
            layout.buildDirectory.dir("generated/rust/$buildType").get().asFile.absolutePath)
    }
    tasks.matching { it.name == "pre${name}Build" }.configureEach { dependsOn(native) }
}
