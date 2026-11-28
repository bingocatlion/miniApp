# Owl SDK Desktop Runtime Glue

Desktop platforms do not pass OS handles through UniFFI. The SDK core stays platform-neutral; desktop apps own socket permissions, firewall prompts, sandbox entitlements, and network interface selection before starting P2P LAN discovery.

The [mini-program host launch guide](../../../docs/detailed-design/sdk/host-launch.md) includes a Rust desktop example for handling launch approval, offline packages, and local uninstall. Compile the example on the desktop host with `cargo test --locked -p mp-sdk-core --doc mini_updates`.

## Runtime Contract

| Platform | Runtime action | Native context |
| --- | --- | --- |
| macOS | Verify sandbox entitlement and local network reachability before discovery. | No handle passed to UniFFI. |
| Linux | Verify UDP multicast route, firewall, and selected interface. | No handle passed to UniFFI. |
| Windows | Verify Winsock networking and Defender Firewall inbound UDP allowance. | No HWND / HANDLE passed to UniFFI. |

Desktop runtime initialization is therefore a diagnostic no-op from the SDK boundary perspective: it returns `initialized=true` when the host process can continue, and any permission/firewall issue must be exposed as an actionable diagnostic in the app layer.

## Common Acceptance

Run from the workspace root:

```bash
TMPDIR=/Volumes/CodeMain/tmp bash sdk-workspace/scripts/p2p-discovery-loopback-test.sh
```

Expected output:

- `PASS discovered`
- `PASS app isolation`
- `PASS endpoint changed`
- `PASS expired`

Then run at least one real two-device or two-host test on the same Wi-Fi/VLAN. If loopback passes but cross-host discovery fails, treat it as a LAN multicast/firewall/interface issue until packet capture proves otherwise.

## Diagnostics Checklist

| Check | macOS | Linux | Windows |
| --- | --- | --- | --- |
| Same subnet / VLAN | `ifconfig` / Network Settings | `ip addr` | `ipconfig` |
| Multicast route | `netstat -rn` | `ip route show` | `route print` |
| Firewall | Application Firewall | `ufw` / `firewalld` / nftables | Defender Firewall |
| UDP listener | `lsof -nP -iUDP` | `ss -ulpn` | `netstat -ano -p udp` |
| Packet capture | `sudo tcpdump -ni <iface> udp` | `sudo tcpdump -ni <iface> udp` | Wireshark |

See platform-specific notes:

- [macOS](macos/README.md)
- [Linux](linux/README.md)
- [Windows](windows/README.md)
