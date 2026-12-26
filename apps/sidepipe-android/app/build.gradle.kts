import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val signingProps = Properties().apply {
    val homeProps = file(System.getProperty("user.home") + "/.sidepipe/keystore.properties")
    if (homeProps.exists()) {
        homeProps.inputStream().use { load(it) }
    }
}

android {
    namespace = "com.sidepipe.companion"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.sidepipe.companion"
        minSdk = 26
        targetSdk = 35
        versionCode = 6
        versionName = "0.1.5"
    }

    signingConfigs {
        create("release") {
            val ksPath = System.getenv("SIDEPIPE_KEYSTORE_PATH") ?: signingProps.getProperty("storeFile")
            val ksPass = System.getenv("KEYSTORE_PASSWORD") ?: signingProps.getProperty("storePassword")
            val alias = System.getenv("KEY_ALIAS") ?: signingProps.getProperty("keyAlias") ?: "sidepipe"
            val keyPass = System.getenv("KEY_PASSWORD") ?: signingProps.getProperty("keyPassword") ?: ksPass
            val ksFile = if (!ksPath.isNullOrBlank()) file(ksPath) else null
            if (ksFile != null && ksFile.exists() && !ksPass.isNullOrBlank()) {
                storeFile = ksFile
                storePassword = ksPass
                keyAlias = alias
                keyPassword = keyPass
            } else {
                initWith(signingConfigs.getByName("debug"))
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.work:work-runtime-ktx:2.10.0")
    implementation("com.google.android.material:material:1.12.0")
}
