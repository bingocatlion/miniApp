# Windows Runtime Glue

Windows apps must own Winsock startup, firewall consent, and network profile diagnostics outside UniFFI. No HWND or native handle is passed to SDK core.

## App Requirements

- Ensure the process can open UDP sockets through Winsock.
- Ask users to allow the app through Microsoft Defender Firewall for private networks.
- Prefer Private network profile for LAN discovery; Public profile commonly blocks inbound UDP.

## Discovery Diagnostics

```powershell
ipconfig
route print
netstat -ano -p udp
Get-NetConnectionProfile
Get-NetFirewallRule | ? DisplayName -like "*Mp*"
```

Packet capture should be done with Wireshark on the active Wi-Fi/Ethernet adapter.

Acceptance:

1. Windows native loopback discovery passes when the Rust native binary/test is available.
2. Windows to Android/iOS on the same Wi-Fi discovers at least one peer after Defender Firewall allows private-network UDP.
3. If the network profile is Public or firewall blocks inbound UDP, the app reports a diagnostic and offers manual ticket fallback.

## Common Failure Modes

- Defender Firewall prompt denied or only Public profile allowed.
- VPN adapter has higher route priority than Wi-Fi/Ethernet.
- Router AP isolation blocks client-to-client UDP.
- Corporate endpoint security blocks multicast listeners.
