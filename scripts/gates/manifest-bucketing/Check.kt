import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

private const val p1 = 0x9e3779b185ebca87uL
private const val p2 = 0xc2b2ae3d27d4eb4fuL
private const val p3 = 0x165667b19e3779f9uL
private const val p4 = 0x85ebca77c2b2ae63uL

/** Rotates an unsigned XXH64 accumulator. */
private fun rotate(value: ULong, shift: Int) = (value shl shift) or (value shr (64 - shift))

/** Mixes one little-endian word into a stripe. */
private fun round(prior: ULong, word: ULong) = rotate(prior + word * p2, 31) * p1

/** Checks seed-zero XXH64 for the fixed device-digest and UUID input. */
private fun bucket(bytes: ByteArray): Int {
    check(bytes.size == 48)
    val words = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
    val stripes = listOf(p1 + p2, p2, 0uL, 0uL - p1).map { round(it, words.long.toULong()) }
    val shifts = listOf(1, 7, 12, 18)
    var hash = stripes.indices.fold(0uL) { sum, i -> sum + rotate(stripes[i], shifts[i]) }
    for (stripe in stripes) hash = (hash xor round(0uL, stripe)) * p1 + p4
    hash += 48uL
    while (words.hasRemaining()) hash = rotate(hash xor round(0uL, words.long.toULong()), 27) * p1 + p4
    hash = (hash xor (hash shr 33)) * p2
    hash = (hash xor (hash shr 29)) * p3
    return ((hash xor (hash shr 32)) % 100uL).toInt()
}

/** Compares the Kotlin reference with all the shared MF-05 vectors. */
fun main() {
    var count = 0
    System.`in`.bufferedReader().lineSequence().forEach { line ->
        val (device, miniapp, expected) = line.split('\t')
        val id = UUID.fromString(miniapp)
        val digest = device.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        val bytes = ByteBuffer.allocate(48).put(digest).putLong(id.mostSignificantBits).putLong(id.leastSignificantBits).array()
        check(bucket(bytes) == expected.toInt()) { "MF-05 mismatch: $line" }
        count++
    }
    check(count == 20)
    println("Kotlin matched the $count MF-05 vectors")
}
