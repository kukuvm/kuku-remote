// Android 3-Flavor Gradle configuration (`docs/08-KUKU-REMOTE-ARCHITECTURE.md` §6.2)
// Produces 3 distinct applicationId APKs from a single codebase with compile-time Manifest & DEX isolation:
//   1. `controller` -> `com.kukuvm.remote`       (App-Store compliant, 0 sensitive permissions)
//   2. `agent`      -> `com.kukuvm.remote.agent` (Lightweight Accessibility + MediaProjection daemon)
//   3. `full`       -> `com.kukuvm.remote.full`  (Website flagship all-in-one, immune to OEM store hijack)

import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.kukuvm.remote.plugin"
    compileSdk = 36

    defaultConfig {
        minSdk = 29
        consumerProguardFiles("consumer-rules.pro")
    }

    flavorDimensions += "edition"
    productFlavors {
        create("controller") {
            dimension = "edition"
            buildConfigField("String", "KUKU_FLAVOR", "\"controller\"")
            buildConfigField("String", "KUKU_APP_ID", "\"com.kukuvm.remote\"")
        }
        create("agent") {
            dimension = "edition"
            buildConfigField("String", "KUKU_FLAVOR", "\"agent\"")
            buildConfigField("String", "KUKU_APP_ID", "\"com.kukuvm.remote.agent\"")
        }
        create("full") {
            dimension = "edition"
            buildConfigField("String", "KUKU_FLAVOR", "\"full\"")
            buildConfigField("String", "KUKU_APP_ID", "\"com.kukuvm.remote.full\"")
        }
    }

    sourceSets {
        named("controller") {
            manifest.srcFile("src/controller/AndroidManifest.xml")
            java.srcDirs("src/controllerMain/kotlin")
        }
        named("agent") {
            manifest.srcFile("src/agent/AndroidManifest.xml")
            java.srcDirs("src/agentMain/kotlin")
        }
        named("full") {
            manifest.srcFile("src/full/AndroidManifest.xml")
            java.srcDirs("src/controllerMain/kotlin", "src/agentMain/kotlin")
        }
    }

    buildFeatures {
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

dependencies {
    implementation(project(":tauri-android"))
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.activity:activity-ktx:1.9.3")
}
