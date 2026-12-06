#!/usr/bin/env python3
"""Check that simulator P2P probes require the intended transport path."""

import base64
import importlib.util
import json
import os
from pathlib import Path
from unittest import TestCase, main
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "cross_p2p", Path(__file__).with_name("android-ios-p2p-probe.py")
)
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class EndpointTicketTest(TestCase):
    """Supply signed-registration fixtures at the PostgreSQL boundary."""

    def test_relay_mode_accepts_only_the_configured_loopback_relay(self):
        environment = {
            "DATABASE_URL": "postgresql://127.0.0.1/fixture",
            "MP_P2P_RELAY_PORT": "48211",
        }
        report = probe.LISTENER + b'"' + b"a" * 52 + b'"'

        def ticket(*addresses):
            blob = json.dumps({"addrs": addresses}).encode()
            return "mp-iroh-v1:" + base64.urlsafe_b64encode(blob).decode().rstrip("=")

        relay = {"Relay": "http://127.0.0.1:48211/"}
        with patch.dict(os.environ, environment):
            with patch.object(probe.subprocess, "check_output", return_value=ticket(relay)):
                self.assertEqual(probe.endpoint_port(report), 48211)
            for addresses in (
                [{"Relay": "http://127.0.0.1:48212/"}],
                [{"Relay": "https://example.invalid/"}],
                [relay, {"Ip": "127.0.0.1:48213"}],
            ):
                with self.subTest(addresses=addresses), patch.object(
                    probe.subprocess, "check_output", return_value=ticket(*addresses)
                ):
                    with self.assertRaisesRegex(ValueError, "relay-only"):
                        probe.endpoint_port(report)


class RelayCaptureTest(TestCase):
    """Checks the traffic evidence without involving the simulator or a relay process."""

    @staticmethod
    def stream(payload, flags=0x82):
        """Build a single unmasked server-to-client WebSocket data frame."""
        header = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n"
        return header + bytes([flags, 126]) + len(payload).to_bytes(2, "big") + payload

    def test_relay_capture_requires_complete_binary_traffic_without_plaintext(self):
        first = self.stream(bytes(range(256)) * 4)
        second = self.stream(bytes(reversed(range(256))) * 4)
        self.assertEqual(probe.verify_relay_captures([first, second]), (2, 2))
        with self.assertRaisesRegex(RuntimeError, "plaintext"):
            probe.verify_relay_captures([first, self.stream(b"n" * 1024)])
        trace = "0195b491-3a8e-7fd4-88d0-d323dc04bc59"
        with self.assertRaisesRegex(RuntimeError, "plaintext"):
            probe.verify_relay_captures([first, self.stream(trace.encode() + b"x" * 1024)], [trace])
        with self.assertRaisesRegex(RuntimeError, "truncated"):
            probe.verify_relay_captures([first, second[:-1]])
        with self.assertRaisesRegex(RuntimeError, "two"):
            probe.verify_relay_captures([first, b"HTTP/1.1 200 OK\r\n\r\n"])


if __name__ == "__main__":
    main()
