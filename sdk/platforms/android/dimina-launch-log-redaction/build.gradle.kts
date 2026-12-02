plugins {
    `java-gradle-plugin`
}

repositories {
    google()
    mavenCentral()
}

dependencies {
    compileOnly("com.android.tools.build:gradle-api:8.2.2")
    implementation("org.ow2.asm:asm-tree:9.6")
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}

gradlePlugin {
    plugins {
        register("diminaLaunchLogRedaction") {
            id = "co.mp.sdk.dimina-launch-log-redaction"
            implementationClass = "co.mp.sdk.instrumentation.DiminaLaunchLogRedactionPlugin"
        }
        register("diminaBridgeTiming") {
            id = "co.mp.sdk.dimina-bridge-timing"
            implementationClass = "co.mp.sdk.instrumentation.DiminaBridgeTimingPlugin"
        }
    }
}
