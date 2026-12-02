plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "com.alkinum.removent"
    compileSdk = 35
    ndkVersion = "27.2.12479018"

    defaultConfig {
        applicationId = "com.alkinum.removent"
        minSdk = 28
        targetSdk = 35
        val configuredVersionCode = (findProperty("versionCode") as String?)
            ?.toIntOrNull()
            ?: System.getenv("ANDROID_VERSION_CODE")?.toIntOrNull()
            ?: 1
        val configuredVersionName = (findProperty("versionName") as String?)
            ?.takeIf { it.isNotBlank() }
            ?: System.getenv("ANDROID_VERSION_NAME")?.takeIf { it.isNotBlank() }
            ?: "0.2.0"
        versionCode = configuredVersionCode
        versionName = configuredVersionName

        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    val releaseKeystorePath = (findProperty("androidKeystorePath") as String?)
        ?: System.getenv("ANDROID_KEYSTORE_PATH")
    val releaseKeystorePassword = (findProperty("androidKeystorePassword") as String?)
        ?: System.getenv("ANDROID_KEYSTORE_PASSWORD")
    val releaseKeyAlias = (findProperty("androidKeyAlias") as String?)
        ?: System.getenv("ANDROID_KEY_ALIAS")
    val releaseKeyPassword = (findProperty("androidKeyPassword") as String?)
        ?: System.getenv("ANDROID_KEY_PASSWORD")
    val hasReleaseSigning = !releaseKeystorePath.isNullOrBlank() &&
        !releaseKeystorePassword.isNullOrBlank() &&
        !releaseKeyAlias.isNullOrBlank() &&
        !releaseKeyPassword.isNullOrBlank()

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            signingConfig = if (hasReleaseSigning) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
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
    buildFeatures {
        compose = true
        buildConfig = true
    }
    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
            assets.srcDir(layout.buildDirectory.dir("generated/noticesAssets"))
        }
    }
    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

val syncThirdPartyNotices by tasks.registering(Sync::class) {
    from(rootProject.file("../mobile/Resources/ThirdPartyNotices.txt"))
    into(layout.buildDirectory.dir("generated/noticesAssets"))
}

tasks.named("preBuild") {
    dependsOn(syncThirdPartyNotices)
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.ui)
    implementation(libs.androidx.ui.graphics)
    implementation(libs.androidx.ui.tooling.preview)
    implementation(libs.androidx.material3)
    implementation(libs.androidx.material.icons)
    implementation(libs.shizuku.api)
    implementation(libs.shizuku.provider)

    testImplementation(libs.junit)
}
