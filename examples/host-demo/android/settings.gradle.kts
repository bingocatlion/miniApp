pluginManagement {
    includeBuild("../../../sdk/platforms/android/dimina-launch-log-redaction")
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
    }
}

rootProject.name = "mp-android-host-demo"
include(":app")
