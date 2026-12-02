package co.mp.demo.android;

import java.util.Base64;

/** Handles already-encrypted bytes at the Android demo's text boundary. */
final class P2pDemoPayload {
    static final int MAX_BYTES = 64 * 1024;
    private static final int MAX_BASE64_CHARS = (MAX_BYTES + 2) / 3 * 4;

    private P2pDemoPayload() {}

    /** Decodes one bounded Base64 ciphertext. */
    static byte[] decode(String input) {
        String text = input.trim();
        if (text.isEmpty() || text.length() > MAX_BASE64_CHARS || text.length() % 4 != 0) {
            throw new IllegalArgumentException("Invalid Base64 ciphertext size");
        }
        byte[] ciphertext = Base64.getDecoder().decode(text);
        if (ciphertext.length > MAX_BYTES || !encode(ciphertext).equals(text)) {
            throw new IllegalArgumentException("Invalid Base64 ciphertext encoding");
        }
        return ciphertext;
    }

    /** Shows the underlying bytes as standard Base64. */
    static String encode(byte[] ciphertext) {
        return Base64.getEncoder().encodeToString(ciphertext);
    }
}
