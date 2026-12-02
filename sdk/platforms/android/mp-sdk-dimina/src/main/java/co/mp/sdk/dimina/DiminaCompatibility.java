package co.mp.sdk.dimina;

import java.util.regex.Pattern;

/** Checks the runtime version advertised by the loaded Dimina dependency. */
final class DiminaCompatibility {
    static final String SUPPORTED_RANGE = "[1.8.0, 1.9.0)";
    private static final Pattern RELEASE = Pattern.compile("1\\.8\\.(?:0|[1-9][0-9]*)(?:\\+[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?");
    private static final Pattern SAFE_VERSION_LABEL = Pattern.compile("[0-9A-Za-z.+-]{1,64}");

    /** Reports an incompatible version to the initializing host. */
    interface Warning {
        void report(String version, String range);
    }

    private DiminaCompatibility() {}

    /** Reads the loaded library instead of the constant inlined from the compile dependency. */
    static String runtimeVersion() {
        try {
            Class<?> build = Class.forName("com.didi.dimina.BuildConfig");
            return (String) build.getField("SDK_VERSION").get(null);
        } catch (ReflectiveOperationException | SecurityException | ClassCastException | LinkageError unavailable) {
            return null;
        }
    }

    /** Emits one advisory for versions outside the supported range. */
    static void check(String declaredVersion, Warning warning) {
        String version = declaredVersion != null && SAFE_VERSION_LABEL.matcher(declaredVersion).matches()
            ? declaredVersion : "unknown";
        if (!RELEASE.matcher(version).matches()) warning.report(version, SUPPORTED_RANGE);
    }
}
