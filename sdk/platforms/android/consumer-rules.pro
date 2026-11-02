# Consumer ProGuard rules for Owl SDK
# These rules will be applied to apps that use this library

# Keep all public API classes and methods
-keep public class co.mp.sdk.** {
    public *;
}

# Keep UniFFI generated classes
-keep class co.mp.sdk.uniffi.** { *; }

# Keep native methods
-keepclasseswithmembernames class * {
    native <methods>;
}

# Keep callback interfaces
-keep interface co.mp.sdk.**Listener {
    *;
}

# Keep data classes and enums
-keep class co.mp.sdk.**$* {
    *;
}

# Keep exception classes
-keep class co.mp.sdk.**Exception {
    *;
}

# Kotlin coroutines
-keepnames class kotlinx.coroutines.internal.MainDispatcherFactory {}
-keepnames class kotlinx.coroutines.CoroutineExceptionHandler {}

# Serialization
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.AnnotationsKt
-keep class com.coremedia.iso.** { *; }
-keep class com.googlecode.mp4parser.** { *; }
