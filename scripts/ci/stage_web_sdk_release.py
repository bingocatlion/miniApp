"""Stage the Web host's npm prerelease package for a private registry."""

import argparse
from hashlib import sha256
from ipaddress import ip_address
import json
from pathlib import Path
import subprocess
import tarfile
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from verify_sdk_versions import REPO, read_workspace_versions, verify_sdk_versions


WEB_HOST = "@mp/host-web"
PUBLIC_REGISTRIES = {"registry.npmjs.org", "registry.yarnpkg.com"}


def private_registry_url(value):
    """Accept an explicit HTTPS registry, with HTTP permitted for local testing."""
    parsed = urlsplit(value)
    host = (parsed.hostname or "").rstrip(".")
    try:
        loopback = ip_address(host).is_loopback
    except ValueError:
        loopback = host == "localhost"
    if (
        not host
        or host in PUBLIC_REGISTRIES
        or parsed.username is not None
        or parsed.password is not None
        or parsed.query
        or parsed.fragment
        or not (parsed.scheme == "https" or (parsed.scheme == "http" and loopback))
    ):
        raise ValueError("Expected a private HTTPS registry or a loopback registry URL without credentials")
    return value.rstrip("/") + "/"


def verify_archive(archive, expected):
    """Check the npm metadata and both root exports inside the actual release tarball."""
    with tarfile.open(archive, "r:gz") as package:
        with package.extractfile("package/package.json") as metadata:
            packaged = json.load(metadata)
        for key in ("name", "version", "publishConfig"):
            if packaged.get(key) != expected[key]:
                raise ValueError(f"Packaged Web SDK has unexpected {key}")
        if packaged.get("private"):
            raise ValueError("Packaged Web SDK is marked private")
        files = {member.name for member in package.getmembers() if member.isfile()}
        for entry in ("types", "import"):
            path = packaged["exports"]["."][entry]
            if not path.startswith("./dist/") or "package/" + path.removeprefix("./") not in files:
                raise ValueError(f"Packaged Web SDK lacks a valid {entry} export: {path}")


def stage_release(package_source, registry, version, output):
    """Create a release tarball from the current Web host source."""
    registry = private_registry_url(registry)
    manifest = json.loads((package_source / "package.json").read_text(encoding="utf-8"))
    if manifest.get("name") != WEB_HOST or manifest.get("version") != version:
        raise ValueError(f"Expected Web host manifest for {WEB_HOST}@{version}")
    if output.exists() or output.is_symlink():
        raise FileExistsError(f"Web SDK release directory already exists: {output}")

    manifest.pop("private", None)
    manifest["publishConfig"] = {"registry": registry, "access": "restricted"}
    output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".web-sdk-stage-", dir=output.parent) as directory:
        staging = Path(directory).resolve()
        package = staging / "package"
        staged = staging / "release"
        package.mkdir()
        staged.mkdir()
        subprocess.run(
            ["npm", "run", "build", "--", "--outDir", package / "dist"], cwd=package_source, check=True
        )
        (package / "package.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        subprocess.run(
            ["npm", "pack", "--offline", "--ignore-scripts", "--cache", staging / "cache",
             "--pack-destination", staged],
            cwd=package,
            check=True,
        )
        archive = staged / f"mp-host-web-{version}.tgz"
        verify_archive(archive, manifest)
        receipt = {
            "name": WEB_HOST,
            "version": version,
            "registry": registry,
            "artifact": archive.name,
            "sha256": sha256(archive.read_bytes()).hexdigest(),
        }
        (staged / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        staged.rename(output)


def main():
    """Build the Web host at the core version and stage it for release."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--registry", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        version = verify_sdk_versions(REPO, read_workspace_versions(REPO))
        stage_release(REPO / "sdk/platforms/web", args.registry, version, args.output)
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as error:
        parser.exit(1, f"Web SDK staging failed: {error}\n")
    print(f"Staged {WEB_HOST}@{version} in {args.output}")


if __name__ == "__main__":
    main()
