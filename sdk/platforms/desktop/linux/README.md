# Linux Runtime Glue

Linux apps do not pass desktop session objects into the SDK. The app wrapper must validate UDP multicast, route selection, and firewall rules before discovery.

## App Requirements

- Bind discovery sockets on the intended LAN interface.
- Allow inbound/outbound UDP discovery traffic in `ufw`, `firewalld`, nftables, or container networking.
- Avoid claiming LAN discovery support in sandboxed/containerized environments unless host networking or multicast forwarding is configured.

## Discovery Diagnostics

```bash
ip addr
ip route show
ss -ulpn
sudo tcpdump -ni <iface> udp
sudo ufw status verbose
```

Acceptance:

1. `scripts/p2p-discovery-loopback-test.sh` passes on the target distro.
2. Two Linux hosts on the same subnet discover each other.
3. Linux to Android/iOS on the same Wi-Fi discovers at least one peer or reports AP multicast isolation.

## Common Failure Modes

- `ufw` / `firewalld` blocks inbound UDP.
- WSL2, Docker bridge, or Flatpak sandbox does not forward multicast.
- Multiple NICs route multicast through VPN or virtual interfaces.
- IPv6-only or restricted enterprise network blocks broadcast/multicast.
