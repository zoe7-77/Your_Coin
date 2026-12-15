"""Export a reviewable source snapshot from one commit, excluding live node data."""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import subprocess
import tarfile

ROOT = Path(__file__).resolve().parents[1]
PATHS = ["Cargo.toml", "Cargo.lock", "README.md", "V5.md", "kzg_params.bin",
         "src", "tests", "scripts", "web", "benches", "examples"]


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory")
    args = parser.parse_args()
    revision = git("rev-parse", "--verify", "HEAD^{commit}").decode().strip()
    archive = git("archive", "--format=tar", revision, "--", *PATHS)
    files = {}
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:") as source:
        for item in source:
            if item.isdir():
                continue
            if not item.isfile() or item.name.endswith((".key", ".ycwallet")):
                raise SystemExit(f"unexpected entry {item.name}")
            files[item.name] = sha256(source.extractfile(item).read()).hexdigest()
    for required in ("Cargo.lock", "kzg_params.bin", "src/lib.rs"):
        if required not in files:
            raise SystemExit(f"missing {required}")
    manifest = {"revision": revision, "source.tar": sha256(archive).hexdigest(),
                "files": files}
    data = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode()
    args.output.mkdir()
    (args.output / "source.tar").write_bytes(archive)
    (args.output / "manifest.json").write_bytes(data)
    print(f"revision {revision}\nmanifest.json SHA256 {sha256(data).hexdigest()}")


if __name__ == "__main__":
    main()
