import java.io.File
import java.io.FileInputStream
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val twgAppVersion = (project.findProperty("twgVersion") as String?) ?: "0.1.0"
val twgVersionCode = (project.findProperty("twgVersionCode") as String?)?.toIntOrNull() ?: 1
val twgAppTitle = (project.findProperty("twgAppTitle") as String?) ?: "Tactical Wall Game 3D"
val twgApplicationId = (project.findProperty("twgApplicationId") as String?) ?: "id.twg.app"
val twgAbis = ((project.findProperty("twgAbis") as String?) ?: "arm64-v8a")
    .split(",", "+", ";", " ")
    .map { it.trim() }
    .filter { it.isNotEmpty() }
val localProps = Properties().apply {
    val f = rootProject.file("local.properties")
    if (f.isFile) FileInputStream(f).use { load(it) }
}
val twgNdkVersion = System.getenv("TWG_ANDROID_NDK_VERSION")
    ?.takeIf { it.isNotBlank() }
    ?: localProps.getProperty("ndk.version")?.trim()?.takeIf { it.isNotBlank() }
    ?: "27.0.12077973"

android {
    namespace = "id.twg.app"
    compileSdk = 35
    ndkVersion = twgNdkVersion

    defaultConfig {
        applicationId = twgApplicationId
        minSdk = 26
        targetSdk = 35
        versionCode = twgVersionCode
        versionName = twgAppVersion
        manifestPlaceholders["appLabel"] = twgAppTitle

        ndk {
            abiFilters += twgAbis
        }
    }

    signingConfigs {
        val ksProps = Properties()
        val ksPropsFile = rootProject.file("keystore.properties")
        if (ksPropsFile.isFile) {
            FileInputStream(ksPropsFile).use { ksProps.load(it) }
        }

        val ksPathRaw = System.getenv("TWG_ANDROID_KEYSTORE_PATH")
            ?.takeIf { it.isNotBlank() }
            ?: ksProps.getProperty("storeFile")?.trim()
        val ksFile = ksPathRaw?.takeIf { it.isNotBlank() }?.let { raw ->
            val direct = File(raw)
            if (direct.isAbsolute) direct else rootProject.file(raw)
        }
        val ksStorePass = System.getenv("TWG_ANDROID_KEYSTORE_PASSWORD")
            ?.takeIf { it.isNotBlank() }
            ?: ksProps.getProperty("storePassword")?.trim().orEmpty()
        val ksAlias = System.getenv("TWG_ANDROID_KEY_ALIAS")
            ?.takeIf { it.isNotBlank() }
            ?: ksProps.getProperty("keyAlias")?.trim().orEmpty()
        val ksKeyPass = System.getenv("TWG_ANDROID_KEY_PASSWORD")
            ?.takeIf { it.isNotBlank() }
            ?: ksProps.getProperty("keyPassword")?.trim().orEmpty()

        if (ksFile != null && ksFile.isFile && ksAlias.isNotBlank()) {
            create("release") {
                storeFile = ksFile
                storePassword = ksStorePass
                keyAlias = ksAlias
                keyPassword = ksKeyPass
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
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation("androidx.core:core-ktx:1.15.0")
}
