import Foundation

let p1: UInt64 = 0x9e3779b185ebca87
let p2: UInt64 = 0xc2b2ae3d27d4eb4f
let p3: UInt64 = 0x165667b19e3779f9
let p4: UInt64 = 0x85ebca77c2b2ae63

/// Rotates an unsigned XXH64 accumulator.
func rotate(_ value: UInt64, _ shift: Int) -> UInt64 {
    (value << shift) | (value >> (64 - shift))
}

/// Mixes one little-endian word into a stripe.
func round(_ prior: UInt64, _ word: UInt64) -> UInt64 {
    rotate(prior &+ (word &* p2), 31) &* p1
}

/// Checks seed-zero XXH64 for the fixed device-digest and UUID input.
func bucket(_ bytes: [UInt8]) -> UInt64 {
    precondition(bytes.count == 48)
    func word(_ offset: Int) -> UInt64 {
        (0..<8).reduce(0) { $0 | (UInt64(bytes[offset + $1]) << ($1 * 8)) }
    }
    let stripes = [p1 &+ p2, p2, 0, 0 &- p1].enumerated().map { round($0.element, word($0.offset * 8)) }
    let shifts = [1, 7, 12, 18]
    var hash = stripes.enumerated().reduce(UInt64(0)) { $0 &+ rotate($1.element, shifts[$1.offset]) }
    for stripe in stripes { hash = ((hash ^ round(0, stripe)) &* p1) &+ p4 }
    hash = hash &+ 48
    for offset in [32, 40] { hash = (rotate(hash ^ round(0, word(offset)), 27) &* p1) &+ p4 }
    hash = (hash ^ (hash >> 33)) &* p2
    hash = (hash ^ (hash >> 29)) &* p3
    return (hash ^ (hash >> 32)) % 100
}

var count = 0
while let line = readLine() {
    let fields = line.split(separator: "\t")
    precondition(fields.count == 3)
    let device = Array(fields[0])
    let hash = stride(from: 0, to: 64, by: 2).map { UInt8(String(device[$0...($0 + 1)]), radix: 16)! }
    let id = UUID(uuidString: String(fields[1]))!.uuid
    let bytes = hash + withUnsafeBytes(of: id) { Array($0) }
    precondition(bucket(bytes) == UInt64(fields[2]), "MF-05 mismatch: \(line)")
    count += 1
}
precondition(count == 20)
print("Swift matched the \(count) MF-05 vectors")
