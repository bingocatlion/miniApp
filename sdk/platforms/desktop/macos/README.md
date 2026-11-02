# macOS Runtime Glue

macOS apps must prepare network permissions outside UniFFI before starting P2P LAN discovery.

## App Requirements

- Non-sandboxed apps: ensure the application firewall allows incoming UDP for the app binary.
- Sandboxed apps: enable `com.apple.security.network.client`; enable `com.apple.security.network.server` if the app listens for inbound UDP.
- Flutter macOS: `initializePlatformRuntime` returns a no-op diagnostic with `requiresEntitlement=true`; the Runner entitlements remain the app owner's responsibility.

## Discovery Diagnostics

```bash
ifconfig
netstat -rn
lsof -nP -iUDP | rg -i 'mp|<port>'
sudo tcpdump -ni en0 udp
```

Acceptance:

1. Two macOS processes on the same interface pass `scripts/p2p-discovery-loopback-test.sh`.
2. macOS to Android/iOS on the same Wi-Fi produces `p2p.peer_discovered`.
3. Blocking the app in Firewall produces a visible diagnostic or manual ticket fallback path, not a silent empty peer list.

## Common Failure Modes

- App Sandbox lacks network entitlement.
- Firewall blocks inbound UDP after the first prompt was denied.
- VPN or multiple interfaces route multicast to the wrong interface.
- Corporate/guest Wi-Fi disables client-to-client multicast.
