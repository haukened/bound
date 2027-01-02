plugins { id("com.android.application") version "9.5.3" }

android {
    namespace = "us.hauken.bound"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    buildToolsVersion = "37.0.0"
    defaultConfig {
        applicationId = "us.hauken.bound"
        // The first with key agreement in the Keystore.
        minSdk = 31
        targetSdk = 37
        // Android only takes a higher one in place of another. build.sh counts the commits, as on the other systems.
        versionCode = (findProperty("number") ?: "1").toString().toInt()
        versionName = "0.5.0"
        // The phone's, or the emulator's with -Pabi=x86_64.
        ndk { abiFilters += (findProperty("abi") ?: "arm64-v8a").toString() }
    }
    buildFeatures { buildConfig = true }
    buildTypes {
        debug {
            applicationIdSuffix = ".debug"
            // With what the tests need, but otherwise as people get it.
            if (hasProperty("shrunk")) {
                isDebuggable = false
                isMinifyEnabled = true
                isShrinkResources = true
                proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "keep.pro")
            }
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "keep.pro")
            // Nobody can install it before it's signed, and the key for that is on no computer that builds.
            signingConfig = null
        }
    }
    sourceSets["main"].kotlin.directories.add("src/generated")
    dependenciesInfo { includeInApk = false }
    packaging { resources.excludes += listOf("kotlin/**", "META-INF/**", "DebugProbesKt.bin") }
}

dependencies {
    // Only for the compiler, as the engine's Kotlin has its annotations.
    compileOnly("androidx.annotation:annotation:1.9.1")
    // What the engine's Kotlin calls Rust with.
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    // Reads QR codes. Android has nothing for that without Google's services.
    implementation("com.google.zxing:core:3.5.3")
    // Runs the tests in src/test.
    testImplementation("junit:junit:4.13.2")
}
