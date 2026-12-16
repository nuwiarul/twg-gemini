import java.io.File

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val twgAppVersion = (project.findProperty("twgVersion") as String?) ?: "0.1.0"
val twgVersionCode = (project.findProperty("twgVersionCode") as String?)?.toIntOrNull() ?: 1
val twgAppTitle = (project.findProperty("twgAppTitle") as String?) ?: "Tactical Wall Game 3D"
val twgApplicationId = (project.findProperty("twgApplicationId") as String?) ?: "id.twg.app"

android {
    namespace = "id.twg.app"
    compileSdk = 35

    defaultConfig {
        applicationId = twgApplicationId
        minSdk = 26
        targetSdk = 35
        versionCode = twgVersionCode
        versionName = twgAppVersion
        manifestPlaceholders["appLabel"] = twgAppTitle

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    signingConfigs {
        val ksPath = System.getenv("TWG_ANDROID_KEYSTORE_PATH")
        if (!ksPath.isNullOrBlank() && File(ksPath).isFile) {
            create("release") {
                storeFile = File(ksPath)
                storePassword = System.getenv("TWG_ANDROID_KEYSTORE_PASSWORD") ?: ""
                keyAlias = System.getenv("TWG_ANDROID_KEY_ALIAS") ?: ""
                keyPassword = System.getenv("TWG_ANDROID_KEY_PASSWORD") ?: ""
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
        debug {
            isDebuggable = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }
}

dependencies {
    implementation("androidx.games:games-activity:3.0.5")
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation("androidx.core:core-ktx:1.15.0")
}
