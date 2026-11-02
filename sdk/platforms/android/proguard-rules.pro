# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.kts.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile

# Keep UniFFI generated classes
-keep class co.mp.sdk.uniffi.** { *; }

# Keep native methods
-keepclasseswithmembernames class * {
    native <methods>;
}

# Keep Kotlin coroutines
-keepnames class kotlinx.coroutines.internal.MainDispatcherFactory {}
-keepnames class kotlinx.coroutines.CoroutineExceptionHandler {}
-dontwarn kotlinx.coroutines.flow.**

# Keep serialization classes
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}

# Keep data classes used in FFI
-keep @kotlinx.serialization.Serializable class * {
    *;
}

# Keep enum classes
-keepclassmembers enum * {
    public static **[] values();
    public static ** valueOf(java.lang.String);
}

# Keep callback interfaces
-keep interface co.mp.sdk.** extends java.lang.Object {
    *;
}

# Keep exception classes
-keep class * extends java.lang.Exception {
    *;
}

# Timber logging
-dontwarn org.jetbrains.annotations.**
-keep class timber.log.** { *; }

# Remove debug logging in release builds
-assumenosideeffects class timber.log.Timber* {
    public static *** d(...);
    public static *** v(...);
}

# Keep line numbers for crash reports
-keepattributes SourceFile,LineNumberTable
-renamesourcefileattribute SourceFile

# Owl SDK specific ProGuard rules

# Keep SDK main classes
-keep class co.mp.sdk.MpSdk { *; }
-keep class co.mp.sdk.SdkConfig { *; }
-keep class co.mp.sdk.AndroidAuthManager { *; }
-keep class co.mp.sdk.AndroidFileManager { *; }
-keep class co.mp.sdk.AndroidMessagingClient { *; }

# Keep all result classes for type safety
-keep class co.mp.sdk.*Result* { *; }
-keep class co.mp.sdk.*Status* { *; }

# Keep data classes
-keep class co.mp.sdk.Message { *; }
-keep class co.mp.sdk.FileInfo { *; }
-keep class co.mp.sdk.AuthToken { *; }
-keep class co.mp.sdk.SessionInfo { *; }
-keep class co.mp.sdk.StorageStats { *; }
-keep class co.mp.sdk.FileOperation { *; }
-keep class co.mp.sdk.HealthStatus { *; }

# Keep SDK enums
-keep enum co.mp.sdk.AuthStatus { *; }
-keep enum co.mp.sdk.ConnectionState { *; }
-keep enum co.mp.sdk.LogLevel { *; }
-keep enum co.mp.sdk.StorageBackendType { *; }

# Keep custom exceptions
-keep class co.mp.sdk.SdkInitializationException { *; }

# Keep example classes (for demo purposes)
-keep class co.mp.sdk.examples.** { *; }