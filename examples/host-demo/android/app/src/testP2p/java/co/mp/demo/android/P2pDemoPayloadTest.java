package co.mp.demo.android;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertThrows;

import java.util.Arrays;
import org.junit.Test;

public class P2pDemoPayloadTest {
    /** Preserves the opaque bytes and displays their canonical Base64. */
    @Test public void shouldRoundTripCiphertextWithPastedOuterWhitespace() {
        byte[] ciphertext = P2pDemoPayload.decode(" \n bm4= \t");
        assertArrayEquals(new byte[] {0x6e, 0x6e}, ciphertext);
        assertEquals("bm4=", P2pDemoPayload.encode(ciphertext));
    }

    /** Rejects empty, noncanonical and internally wrapped data before sending. */
    @Test public void shouldRequireCanonicalPaddedBase64() {
        for (String input : new String[] {"", "bm4", "b m4=", "bm5=", "_w=="}) {
            assertThrows(IllegalArgumentException.class, () -> P2pDemoPayload.decode(input));
        }
    }

    /** Counts decoded bytes, including the size whose Base64 length shares the upper bound. */
    @Test public void shouldBoundTheCiphertextBytes() {
        byte[] accepted = new byte[65_536];
        assertEquals(65_536, P2pDemoPayload.decode(P2pDemoPayload.encode(accepted)).length);
        byte[] oversized = new byte[65_537];
        assertThrows(IllegalArgumentException.class, () -> P2pDemoPayload.decode(P2pDemoPayload.encode(oversized)));
    }

    /** Uses the same direct and mailbox fixture representations as the iOS demo. */
    @Test public void shouldPreserveBothNativeProbePayloads() {
        byte[] direct = new byte[1024];
        byte[] queued = new byte[1024];
        Arrays.fill(direct, (byte) 0x6e);
        Arrays.fill(queued, (byte) 0x71);
        assertEquals("bm5u".repeat(341) + "bg==", P2pDemoPayload.encode(direct));
        assertEquals("cXFx".repeat(341) + "cQ==", P2pDemoPayload.encode(queued));
    }
}
