import org.jetbrains.kotlin.gradle.dsl.JvmTarget

buildscript {
    repositories { mavenCentral() }
    dependencies { classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.4.20") }
}

plugins {
    id("com.android.application") version "9.4.0"
}

val sampleId = "wx92269e3b2f304afc"
val sampleDir = providers.gradleProperty("mp.demo.sampleDir")
    .map { rootProject.file(it) }
    .orElse(rootProject.layout.projectDirectory.dir("../../../dimina/shared/jsapp/$sampleId").asFile)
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
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets.getByName("main").assets.srcDir(sampleAssets.get().asFile)
    androidResources.noCompress += listOf("json", "zip")
}

kotlin {
    compilerOptions { jvmTarget.set(JvmTarget.JVM_17) }
}

tasks.named("preBuild").configure { dependsOn(prepareSample) }

dependencies {
    implementation("com.github.didi.dimina:dimina:v1.8.0")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test.uiautomator:uiautomator:2.3.0")
}
