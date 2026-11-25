#!/usr/bin/env python3
"""Run one command with isolated standalone, Sentinel and three-primary Redis fixtures."""

import argparse
from dataclasses import dataclass
import contextlib
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time
import uuid

LOOPBACK = "127.0.0.1"


@dataclass
class Reservation:
    """Retain a port number after releasing the socket."""

    port: int
    socket: socket.socket

    def release(self):
        """Allow Redis or Docker to bind the reserved port."""
        self.socket.close()


def reserve_ports(stack, count):
    """Reserve distinct loopback ports until their Redis processes can bind."""
    reservations = []
    for _ in range(count):
        listener = stack.enter_context(socket.socket())
        listener.bind((LOOPBACK, 0))
        reservations.append(Reservation(listener.getsockname()[1], listener))
    return reservations


def wait_until(check, description):
    """Wait for actual Redis replies and fail with the name of the missing fixture."""
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(0.1)
    raise RuntimeError(f"Redis fixture did not become ready: {description}")


def stop(process):
    """Terminate a process started by this fixture, including any client it is waiting for."""
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


class Fixture:
    """Share configuration and health checks between native and container execution."""

    def __init__(self, root, stack, options, container):
        self.root = root
        self.stack = stack
        self.options = options
        self.container = container

    def tool(self, binary):
        """Resolve one Redis tool inside its own isolated test environment."""
        if self.container:
            return ["docker", "exec", self.container, f"redis-{binary}"]
        return [getattr(self.options, binary)]

    def server(self, name, args):
        """Create a separate directory for every Redis process and retain its startup logs."""
        with (self.root / f"{name}.log").open("w") as log:
            process = subprocess.Popen(self.tool("server") + args, stdout=log, stderr=subprocess.STDOUT)
        self.stack.callback(stop, process)

    def cli(self, port, *args):
        """Inspect a fixture node using its published loopback address."""
        result = subprocess.run(
            self.tool("cli") + ["--raw", "-h", LOOPBACK, "-p", str(port), *map(str, args)],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, timeout=3, check=False,
        )
        return result.stdout.strip()

    def configure(self, reservations):
        """Boot the three modes and return their endpoints after assigning every cluster slot."""
        ports = [reservation.port for reservation in reservations]
        standalone, sentinel, *cluster_ports = ports
        cluster_ports = list(zip(cluster_ports[::2], cluster_ports[1::2]))

        server_root = "/fixture" if self.container else str(self.root)
        bind = "0.0.0.0" if self.container else LOOPBACK
        common = ["--bind", bind, "--save", "", "--appendonly", "no"]
        if self.container:
            # Docker publishes only host loopback ports, but forwards to the container interface.
            common += ["--protected-mode", "no"]
        standalone_dir = self.root / "standalone"
        standalone_dir.mkdir()
        reservations[0].release()
        self.server("standalone", ["--port", str(standalone), "--dir", f"{server_root}/standalone", *common])
        wait_until(lambda: self.cli(standalone, "PING") == "PONG", "standalone")
        # New Redis releases require authenticated cluster-bus traffic by default. These
        # disposable nodes peer only on their loopback namespace and never publish the bus.
        bus_policy = self.cli(standalone, "CONFIG", "GET", "cluster-bus-port-protected-mode")
        bus_options = (
            ["--cluster-bus-port-protected-mode", "no"]
            if bus_policy.startswith("cluster-bus-port-protected-mode\n")
            else []
        )

        sentinel_conf = self.root / "sentinel.conf"
        sentinel_conf.write_text(
            f"bind {bind}\nport {sentinel}\ndir {server_root}\n"
            f"protected-mode {'no' if self.container else 'yes'}\n"
            f"sentinel monitor mymaster {LOOPBACK} {standalone} 1\n"
        )
        reservations[1].release()
        self.server("sentinel", [f"{server_root}/sentinel.conf", "--sentinel"])
        wait_until(
            lambda: self.cli(sentinel, "SENTINEL", "get-master-addr-by-name", "mymaster").endswith(str(standalone)),
            "sentinel",
        )

        for index, (port, bus) in enumerate(cluster_ports):
            node = f"cluster-{index}"
            (self.root / node).mkdir()
            reservations[2 + index * 2].release()
            reservations[3 + index * 2].release()
            self.server(node, [
                "--port", str(port), "--dir", f"{server_root}/{node}", *common,
                "--cluster-enabled", "yes", "--cluster-config-file", "nodes.conf",
                "--cluster-port", str(bus), "--cluster-announce-ip", LOOPBACK,
                *bus_options,
            ])
        wait_until(lambda: all(self.cli(port, "PING") == "PONG" for port, _ in cluster_ports), "cluster nodes")
        leader = cluster_ports[0][0]
        for port, bus in cluster_ports[1:]:
            if self.cli(leader, "CLUSTER", "MEET", LOOPBACK, port, bus) != "OK":
                raise RuntimeError("Redis cluster join failed")
        for (port, _), start, end in zip(cluster_ports, (0, 5462, 10923), (5461, 10922, 16383)):
            if self.cli(port, "CLUSTER", "ADDSLOTSRANGE", start, end) != "OK":
                raise RuntimeError("Redis cluster slot assignment failed")
        wait_until(
            lambda: all("cluster_state:ok" in self.cli(port, "CLUSTER", "INFO") for port, _ in cluster_ports),
            "cluster slots",
        )

        return {
            "MP_TEST_REDIS_URL": f"redis://{LOOPBACK}:{standalone}",
            "MP_TEST_REDIS_SENTINEL_URL": f"redis://{LOOPBACK}:{sentinel}",
            "MP_TEST_REDIS_CLUSTER_NODES": ",".join(f"redis://{LOOPBACK}:{port}" for port, _ in cluster_ports),
            "MP_TEST_REDIS_TOPOLOGY_CONTAINER": self.container or "",
        }


def remove_container(container):
    """Remove only the disposable container whose name this invocation created."""
    subprocess.run(["docker", "rm", "-f", container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=15, check=False)


def start_container(stack, root, image, reservations):
    """Publish the same data ports inside and outside one container for Redis discovery."""
    container = f"mp-test-cache-{uuid.uuid4().hex}"
    stack.callback(remove_container, container)
    published = [reservation for i, reservation in enumerate(reservations) if i < 2 or i % 2 == 0]
    args = ["docker", "run", "--rm", "-d", "--name", container, "--label", "mp.test-env=1"]
    for reservation in published:
        args += ["-p", f"{LOOPBACK}:{reservation.port}:{reservation.port}"]
    # Docker reserves the host side of each port when the container starts.
    for reservation in published:
        reservation.release()
    args += ["--mount", f"type=bind,source={root},target=/fixture", image, "sleep", "infinity"]
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL, timeout=40)
    return container


def main():
    """Run the selected command and always remove owned fixtures on exit."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", default="redis-server")
    parser.add_argument("--cli", default="redis-cli")
    parser.add_argument("--docker-image")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    command = options.command
    if command and command[0] == "--":
        command = command[1:]
    if not command:
        parser.error("a command is required after --")

    def interrupted(signum, _frame):
        """Unwind fixture teardown when the outer runner is interrupted."""
        raise SystemExit(128 + signum)

    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    with tempfile.TemporaryDirectory(prefix="mp-cache-topology-") as directory, contextlib.ExitStack() as stack:
        root = Path(directory).resolve()
        reservations = reserve_ports(stack, 8)
        container = None
        if options.docker_image:
            container = start_container(stack, root, options.docker_image, reservations)
        fixture = Fixture(root, stack, options, container)
        try:
            env = {**os.environ, **fixture.configure(reservations)}
        except Exception:
            for path in root.glob("*.log"):
                print(f"{path.name}:\n{path.read_text()[-4000:]}")
            raise
        process = subprocess.Popen(command, env=env)
        stack.callback(stop, process)
        return process.wait()


if __name__ == "__main__":
    raise SystemExit(main())
