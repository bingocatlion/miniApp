"""Install the Android SDK from this tagged checkout into Maven Local."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from shutil import copyfile
from tempfile import TemporaryDirectory


FILES = {"mp-sdk.aar": "aar", "pom.xml": "pom"}
RELEASE_TAG = re.compile(r"0\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?")


def file_checksum(path):
    """Hash the artifact without holding its native libraries in memory."""
    digest = sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def install_release(checkout, tag, repository):
    """Verify the tagged artifacts and install the versioned pair atomically."""
    receipt = json.loads((checkout / "receipt.json").read_text(encoding="utf-8"))
    if not RELEASE_TAG.fullmatch(tag) or receipt["version"] != tag:
        raise ValueError(f"Expected JitPack tag {receipt['version']}, found {tag}")

    artifact_root = repository / "co/mp/mp-sdk"
    target = artifact_root / tag
    expected = receipt["sha256"]
    artifact_root.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".mp-sdk-", dir=artifact_root) as directory:
        staged = Path(directory) / tag
        staged.mkdir()
        for source, extension in FILES.items():
            artifact = staged / f"mp-sdk-{tag}.{extension}"
            copyfile(checkout / source, artifact)
            if file_checksum(artifact) != expected[source]:
                raise ValueError(f"Checksum mismatch for {source}")

        if target.exists():
            for source, extension in FILES.items():
                if file_checksum(target / f"mp-sdk-{tag}.{extension}") != expected[source]:
                    raise ValueError(f"Maven Local already has different bytes for {target.name}: {source}")
        else:
            staged.rename(target)
    return target


def main():
    """Install the checkout's release without downloading build dependencies."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--maven-repository", type=Path, default=Path.home() / ".m2/repository")
    args = parser.parse_args()
    try:
        target = install_release(Path(__file__).resolve().parent, args.tag, args.maven_repository)
    except (KeyError, OSError, ValueError) as error:
        parser.exit(1, f"Android JitPack installation failed: {error}\n")
    print(f"Installed co.mp:mp-sdk:{args.tag} in {target}")


if __name__ == "__main__":
    main()
