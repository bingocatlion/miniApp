import java.util.Properties

plugins {
    id("com.android.library") version "8.2.2"
    kotlin("android") version "1.9.22"
    `maven-publish`
    signing
}

android {
    namespace = "co.mp.sdk"
    compileSdk = 34
    providers.gradleProperty("mp.android.ndkDir").orNull?.let { path ->
        val properties = Properties()
        file("$path/source.properties").inputStream().use { properties.load(it) }
        ndkVersion = requireNotNull(properties.getProperty("Pkg.Revision"))
        ndkPath = path
    }
    
    defaultConfig {
        minSdk = 21
        targetSdk = 34
        
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        consumerProguardFiles("consumer-rules.pro")
        providers.gradleProperty("mp.android.abis").orNull?.let { abis ->
            ndk {
                abiFilters += abis.split(',')
            }
        }
    }
    
    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }
    
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    
    kotlinOptions {
        jvmTarget = "17"
    }
    
    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
        getByName("androidTest") {
            assets.srcDirs("../../../demos")
            if (providers.gradleProperty("mp.p2p").orNull == "true") {
                java.srcDir("src/androidTestP2p/kotlin")
            }
            if (providers.gradleProperty("mp.android.imProbe").orNull == "true") {
                java.srcDirs("src/androidTestIm/kotlin", "../../bindings-ffi/tests/kotlin-im")
            }
            if (providers.gradleProperty("mp.android.legacyClient").orNull == "true") {
                java.srcDir("src/androidTestLegacy/kotlin")
            }
        }
        getByName("test") {
            resources.srcDirs("../../../demos")
        }
    }
    
    publishing {
        singleVariant("release") {
            withSourcesJar()
            withJavadocJar()
        }
    }
}

dependencies {
    implementation("androidx.core:core:1.12.0")
    implementation("androidx.annotation:annotation:1.7.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.7.3")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.7.3")
    implementation("com.googlecode.mp4parser:isoparser:1.0.6")
    implementation("androidx.media3:media3-transformer:1.4.1")
    implementation("androidx.media3:media3-muxer:1.4.1")
    implementation("com.airbnb.android:lottie:6.7.1") {
        // Composition draws LottieDrawable into a bitmap. Host applications provide their own view dependencies.
        exclude(group = "androidx.appcompat", module = "appcompat")
    }
    // Android runtime needs jnidispatch from jni/* in AAR; the plain JAR lacks Android native slices.
    implementation("net.java.dev.jna:jna:5.14.0@aar")
    
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20240303")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.7.3")
    androidTestImplementation("androidx.test.ext:junit:1.1.5")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.1")
    if (providers.gradleProperty("mp.android.imProbe").orNull == "true") {
        androidTestImplementation("org.bouncycastle:bcprov-jdk15to18:1.81")
    }
}

publishing {
    publications {
        create<MavenPublication>("release") {
            groupId = "co.mp"
            artifactId = "mp-sdk"
            version = "0.1.0"
            
            afterEvaluate {
                from(components["release"])
            }
            
            pom {
                name.set("Owl SDK for Android")
                description.set("Multi-platform SDK for authentication, file management, and messaging")
                url.set("https://github.co/mp/sdk")
                
                licenses {
                    license {
                        name.set("MIT")
                        url.set("https://opensource.org/licenses/MIT")
                    }
                }
                
                developers {
                    developer {
                        id.set("mp")
                        name.set("Mp Team")
                        email.set("team@owl.example.com")
                    }
                }
                
                scm {
                    connection.set("scm:git:git://github.co/mp/sdk.git")
                    developerConnection.set("scm:git:ssh://github.com:mp/sdk.git")
                    url.set("https://github.co/mp/sdk")
                }
            }
        }
    }
    
    repositories {
        maven {
            name = "sonatype"
            url = uri("https://s01.oss.sonatype.org/service/local/staging/deploy/maven2/")
            credentials {
                username = project.findProperty("ossrhUsername") as String? ?: ""
                password = project.findProperty("ossrhPassword") as String? ?: ""
            }
        }
    }
}

signing {
    useGpgCmd()
    sign(publishing.publications["release"])
}
