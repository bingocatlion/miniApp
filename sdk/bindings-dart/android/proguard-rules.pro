# Owl SDK ProGuard Rules

# Keep all public classes and methods in the plugin
-keep public class co.mp.sdk.** { *; }

# Keep Flutter plugin interface
-keep class io.flutter.plugin.** { *; }
-keep class io.flutter.embedding.** { *; }

# Keep native method signatures
-keepclasseswithmembernames class * {
    native <methods>;
}

# Keep FFI-related classes
-keep class dart.ffi.** { *; }

# Prevent obfuscation of callback interfaces
-keep interface co.mp.sdk.**$*Callback { *; }
-keep interface co.mp.sdk.**$*Listener { *; }

# Keep enums
-keepclassmembers enum * {
    public static **[] values();
    public static ** valueOf(java.lang.String);
}

# Keep Parcelable implementations
-keep class * implements android.os.Parcelable {
    public static final android.os.Parcelable$Creator *;
}

# Keep serialization-related classes
-keepclassmembers class * implements java.io.Serializable {
    static final long serialVersionUID;
    private static final java.io.ObjectStreamField[] serialPersistentFields;
    private void writeObject(java.io.ObjectOutputStream);
    private void readObject(java.io.ObjectInputStream);
    java.lang.Object writeReplace();
    java.lang.Object readResolve();
}

# Suppress warnings for missing classes that are not used
-dontwarn java.lang.invoke.**
-dontwarn javax.annotation.**