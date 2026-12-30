plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Una sola versione per PC e telefono: quella di Cargo.toml.
val piri = Regex("(?m)^version = \"(\\d+)\\.(\\d+)\\.(\\d+)\"")
    .find(rootDir.resolve("../Cargo.toml").readText())!!.groupValues.drop(1).map(String::toInt)

android {
    namespace = "io.github.topolinocamperino.piri"
    compileSdk = 36
    defaultConfig {
        applicationId = namespace
        minSdk = 29
        targetSdk = 36
        versionName = piri.joinToString(".")
        versionCode = piri[0] * 1_000_000 + piri[1] * 1_000 + piri[2]
    }
    signingConfigs {
        // Android aggiorna un'app solo se la firma è sempre la stessa.
        System.getenv("PIRI_ANDROID_KEYSTORE")?.let {
            create("release") {
                storeFile = file(it)
                storePassword = System.getenv("PIRI_ANDROID_PASSWORD")
                keyAlias = "piri"
                keyPassword = storePassword
            }
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = signingConfigs.findByName("release")
        }
        debug { applicationIdSuffix = ".prova" }
    }
    buildFeatures { buildConfig = true }
    androidResources { localeFilters += listOf("en", "it") }
    dependenciesInfo { includeInApk = false }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin { jvmToolchain(21); compilerOptions { jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17 } }

dependencies {
    implementation("androidx.core:core:1.17.0")
    implementation("androidx.activity:activity:1.11.0")
    testImplementation("junit:junit:4.13.2")
}
