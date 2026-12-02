pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        maven("https://jitpack.io") {
            content { includeGroup("com.github.didi.dimina") }
        }

        // Sonatype snapshots (for development versions)
        maven {
            url = uri("https://s01.oss.sonatype.org/content/repositories/snapshots/")
        }
    }
}

rootProject.name = "mp-sdk-android"

include(":mp-sdk-dimina")

// The examples app is the upstream P2P chat demo. P2P is off by default (user decision 2026-10-27; the .so is built
// without it), so the module is included only for a P2P build: ./gradlew -Pmp.p2p=true … with MP_P2P_IROH=true.
if (providers.gradleProperty("mp.p2p").orNull == "true") {
    include(":examples")
}
