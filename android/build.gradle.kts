plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.networkmonitor.android"
    compileSdk = 36
    buildToolsVersion = "36.0.0"

    defaultConfig {
        minSdk = 24
        targetSdk = 34
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        buildConfig = false
    }
}

dependencies {
    // SDK Android + org.json uniquement : aucune dépendance AndroidX.
    testImplementation("junit:junit:4.13.2")
    // Implémentation réelle d'org.json pour les tests JVM (android.jar est un stub).
    testImplementation("org.json:json:20240303")
}
