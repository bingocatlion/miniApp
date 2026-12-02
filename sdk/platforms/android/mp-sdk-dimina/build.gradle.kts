plugins {
    id("com.android.library")
}

android {
    namespace = "co.mp.sdk.dimina"
    compileSdk = 36

    defaultConfig {
        minSdk = 21
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    api(project(":"))
    compileOnly("com.github.didi.dimina:dimina:v1.8.0") { isTransitive = false }
    compileOnly("androidx.activity:activity:1.10.1")
    implementation("androidx.core:core:1.16.0")
    implementation("org.jetbrains.kotlin:kotlin-stdlib:1.9.22")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.7.3")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
    testImplementation("com.github.didi.dimina:dimina:v1.8.0") { isTransitive = false }
}
