plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "app.hotgirl"
    compileSdk = 35

    defaultConfig {
        applicationId = "app.hotgirl"
        minSdk = 34
        targetSdk = 35
        versionCode = 3
        versionName = "0.2.0-beta.1"
    }

    // Release signing from the environment (used by the Release workflow);
    // without HOTGIRL_KEYSTORE the release APK stays unsigned.
    val keystore = System.getenv("HOTGIRL_KEYSTORE")
    signingConfigs {
        if (keystore != null) {
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("HOTGIRL_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("HOTGIRL_KEY_ALIAS")
                keyPassword = System.getenv("HOTGIRL_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (keystore != null) {
                signingConfig = signingConfigs.getByName("release")
            }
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
    // QR scanning through Google Play services: no camera permission needed.
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
}
