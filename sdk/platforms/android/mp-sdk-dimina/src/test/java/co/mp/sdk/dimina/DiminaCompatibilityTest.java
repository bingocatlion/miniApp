package co.mp.sdk.dimina;

import java.util.ArrayList;
import java.util.List;
import org.junit.Test;

import static org.junit.Assert.assertEquals;

/** Verifies that a version outside the published range is advisory. */
public final class DiminaCompatibilityTest {
    /** Emits one diagnostic for 1.9.2 and returns to the initialization sequence. */
    @Test
    public void reportsAnUnsupportedVersionOnceAndContinues() {
        List<String> notifications = new ArrayList<>();

        DiminaCompatibility.check("1.9.2", (version, range) ->
            notifications.add(version + " " + range));
        notifications.add("ready");

        assertEquals(List.of("1.9.2 [1.8.0, 1.9.0)", "ready"), notifications);
    }

    /** Includes stable patches and optional build metadata for the supported minor version. */
    @Test
    public void acceptsStableVersionsInTheSupportedMinor() {
        List<String> warnings = new ArrayList<>();
        for (String version : List.of("1.8.0", "1.8.12", "1.8.12+custom.1")) {
            DiminaCompatibility.check(version, (observed, range) -> warnings.add(observed));
        }
        assertEquals(List.of(), warnings);
    }

    /** Rejects the exclusive upper bound, older releases, and unpublished prereleases. */
    @Test
    public void reportsOutsideReleaseBoundaries() {
        List<String> warnings = new ArrayList<>();
        List<String> unsupported = List.of("1.7.99", "1.9.0", "1.8.0-rc.1", "1.8.01");
        for (String version : unsupported) {
            DiminaCompatibility.check(version, (observed, range) -> warnings.add(observed));
        }
        assertEquals(unsupported, warnings);
    }

    /** Reads the upstream test AAR and keeps malformed labels out of diagnostics. */
    @Test
    public void readsThePublishedAarAndSanitizesUnknownMetadata() {
        assertEquals("1.8.0", DiminaCompatibility.runtimeVersion());
        List<String> warnings = new ArrayList<>();
        DiminaCompatibility.check(null, (observed, range) -> warnings.add(observed));
        DiminaCompatibility.check("not a version\n", (observed, range) -> warnings.add(observed));
        assertEquals(List.of("unknown", "unknown"), warnings);
    }
}
