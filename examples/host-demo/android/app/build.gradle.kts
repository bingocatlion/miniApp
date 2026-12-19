import org.jetbrains.kotlin.gradle.dsl.JvmTarget

buildscript {
    repositories { mavenCentral() }
    dependencies { classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.4.20") }
}

plugins {
    id("com.android.application") version "9.4.0"
    id("co.mp.sdk.dimina-launch-log-redaction")
    id("co.mp.sdk.dimina-bridge-timing") apply false
}

val sampleId = "wx92269e3b2f304afc"
val sampleDir = providers.gradleProperty("mp.demo.sampleDir")
    .map { rootProject.file(it) }
    .orElse(rootProject.layout.projectDirectory.dir("../../../dimina/shared/jsapp/$sampleId").asFile)
val sdkArtifact = providers.gradleProperty("mp.demo.sdkAar")
    .map { rootProject.file(it) }
    .orElse(rootProject.layout.projectDirectory.file("../../../sdk/platforms/android/build/outputs/aar/mp-sdk-android-release.aar").asFile)
val bridgeProbeAssets = providers.gradleProperty("mp.demo.bridgeProbeAssets").map { rootProject.file(it) }
val bridgeAdapter = providers.gradleProperty("mp.demo.bridgeAdapterAar").map { rootProject.file(it) }
val bridgePerf = providers.gradleProperty("mp.demo.bridgePerf").orNull == "true"
if (bridgePerf) apply(plugin = "co.mp.sdk.dimina-bridge-timing")
val p2pDemo = providers.gradleProperty("mp.demo.p2p").orNull == "true"
val p2pSender = providers.gradleProperty("mp.demo.p2pSender").orNull == "true"
require(!p2pSender || p2pDemo) { "Enable mp.demo.p2p for the isolated P2P sender APK" }
val sampleAssets = layout.buildDirectory.dir("generated/sample-assets")
val prepareSample = tasks.register<Sync>("prepareSample") {
    from(sampleDir) { include("config.json", "$sampleId.zip") }
    into(sampleAssets.map { it.dir("jsapp/$sampleId") })
    doFirst {
        require(sampleDir.get().resolve("config.json").isFile && sampleDir.get().resolve("$sampleId.zip").isFile) {
            "Provide the Dimina sample directory with -Pmp.demo.sampleDir"
        }
    }
}

android {
    namespace = "co.mp.demo.android"
    compileSdk = 36

    defaultConfig {
        applicationId = "co.mp.demo.android"
        minSdk = 26
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk { abiFilters += "arm64-v8a" }
        val firebaseResources = mapOf(
            "google_app_id" to "mp.demo.firebaseAppId",
            "gcm_defaultSenderId" to "mp.demo.firebaseSenderId",
            "project_id" to "mp.demo.firebaseProjectId",
            "google_api_key" to "mp.demo.firebaseApiKey",
        ).mapValues { (_, property) -> providers.gradleProperty(property).orNull }
        if (firebaseResources.values.any { it != null }) {
            require(firebaseResources.values.all { !it.isNullOrBlank() }) { "Supply all four Firebase project properties" }
            firebaseResources.forEach { (name, value) -> resValue("string", name, requireNotNull(value)) }
        }
    }

    if (p2pSender) buildTypes.getByName("debug").applicationIdSuffix = ".p2psender"

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets.getByName("main").assets.directories.add(sampleAssets.get().asFile.path)
    if (p2pDemo) {
        sourceSets.getByName("main").apply {
            kotlin.directories.add("src/p2p/kotlin")
            java.srcDir("src/p2p/java")
            res.srcDir("src/p2p/res")
        }
        for (variant in listOf("debug", "release")) {
            sourceSets.getByName(variant).manifest.srcFile("src/p2p/AndroidManifest.xml")
        }
        sourceSets.getByName("test").java.srcDir("src/testP2p/java")
        sourceSets.getByName("androidTest").kotlin.directories.add("src/androidTestP2p/kotlin")
    }
    if (providers.gradleProperty("mp.demo.imProbe").orNull == "true") {
        sourceSets.getByName("androidTest").kotlin.directories.add("src/androidTestIm/kotlin")
    }
    if (providers.gradleProperty("mp.demo.nativeAccountProbe").orNull == "true") {
        sourceSets.getByName("androidTest").kotlin.directories.add("src/androidTestNativeAccount/kotlin")
    }
    if (bridgeProbeAssets.isPresent) {
        sourceSets.getByName("debug").assets.directories.add(bridgeProbeAssets.get().path)
        sourceSets.getByName("androidTest").kotlin.directories.add("src/androidTestBridge/kotlin")
        sourceSets.getByName("androidTest").assets.directories.add(
            rootProject.file("../../../sdk/tests/bridge-fixtures").path,
        )
    }
    if (bridgePerf) {
        require(bridgeProbeAssets.isPresent) { "The BR-06 probe requires the bridge fixture assets" }
        sourceSets.getByName("debug").java.srcDir("src/bridgePerf/java")
        sourceSets.getByName("androidTest").kotlin.directories.add("src/androidTestBridgePerf/kotlin")
    }
    androidResources.noCompress += listOf("json", "zip")
}

kotlin {
    compilerOptions { jvmTarget.set(JvmTarget.JVM_17) }
}

tasks.named("preBuild").configure {
    dependsOn(prepareSample)
    doFirst {
        require(sdkArtifact.get().isFile) { "Build the host and IM Android SDK AAR and pass -Pmp.demo.sdkAar" }
        require(!p2pDemo || providers.gradleProperty("mp.demo.sdkAar").isPresent) {
            "Pass a P2P-enabled Android SDK AAR with -Pmp.demo.sdkAar when mp.demo.p2p=true"
        }
    }
}

dependencies {
    implementation("com.github.didi.dimina:dimina:v1.8.0")
    implementation(files(sdkArtifact))
    if (bridgeProbeAssets.isPresent) {
        val adapter = bridgeAdapter.orNull
        require(adapter?.isFile == true) { "Pass a built -Pmp.demo.bridgeAdapterAar for the bridge worker probe" }
        debugImplementation(files(adapter))
        androidTestImplementation("androidx.activity:activity:1.10.1")
    }
    implementation("net.java.dev.jna:jna:5.14.0@aar")
    implementation("org.bouncycastle:bcprov-jdk15to18:1.81")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.7.3")
    implementation("androidx.lifecycle:lifecycle-process:2.9.3")
    implementation("com.google.firebase:firebase-messaging:25.0.1")
    if (p2pDemo) testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test.uiautomator:uiautomator:2.3.0")
}
