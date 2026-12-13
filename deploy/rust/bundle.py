"""Create a signed release from a trusted native Cargo build and its locked checkout."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import stat
import subprocess
import tomllib
from urllib.parse import quote

REPO = Path(__file__).resolve().parents[2]
ARTIFACTS = ("comitia-rs", "sbom.cdx.json")
FILES = (*ARTIFACTS, "manifest.json", "manifest.sig")
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def inventory(directory, version):
    data = {"version": version, "sha256": {name: digest(directory / name) for name in ARTIFACTS}}
    return (json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n").encode()


def check_key(path, private=False):
    mode = path.lstat().st_mode
    if not stat.S_ISREG(mode) or mode & (0o077 if private else 0o022):
        raise ValueError("unsafe key type or permissions")


def check_signature(directory, trusted_key):
    check_key(trusted_key)
    subprocess.run(["openssl", "dgst", "-sha256", "-verify", trusted_key.resolve(),
                    "-signature", directory / "manifest.sig", directory / "manifest.json"],
                   stdout=subprocess.DEVNULL, check=True, timeout=30)


def sbom(binary_hash):
    host = next(line.removeprefix("host: ") for line in
                subprocess.check_output(["rustc", "-vV"], text=True, cwd=REPO).splitlines()
                if line.startswith("host: "))
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--offline", "--format-version", "1",
         "--filter-platform", host], cwd=REPO))
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    root, = (i for i in metadata["workspace_members"] if packages[i]["name"] == "comitia-cli")
    with (REPO / "Cargo.lock").open("rb") as lock:
        checksums = {(p["name"], p["version"]): p["checksum"]
                     for p in tomllib.load(lock)["package"] if p.get("source") == REGISTRY}

    # Cargo IDs for local packages contain absolute paths. Publish stable IDs
    # instead and refuse sources without an unambiguous identity in this build.
    components = {}
    refs = {}
    edges = {}
    todo = [root]
    while todo:
        ident = todo.pop()
        if ident in refs:
            continue
        p = packages[ident]
        name, version = p["name"], p["version"]
        ref = f"{name}@{version}"
        if ref in components:
            raise ValueError("ambiguous dependency identity")
        component = {"bom-ref": ref, "type": "library", "name": name, "version": version}
        if ident == root:
            component.update(type="application", name="comitia-rs",
                             hashes=[{"alg": "SHA-256", "content": binary_hash}])
        elif p["source"] == REGISTRY:
            component["purl"] = f"pkg:cargo/{name}@{quote(version, safe='')}"
            component["hashes"] = [{"alg": "SHA-256", "content": checksums[name, version]}]
        elif ident not in metadata["workspace_members"]:
            raise ValueError("unsupported dependency source")
        components[ref] = component
        refs[ident] = ref
        edges[ref] = {d["pkg"] for d in nodes[ident]["deps"]
                      if any(k["kind"] != "dev" for k in d["dep_kinds"])}
        todo.extend(edges[ref])

    return {"bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
            "metadata": {"component": components.pop(refs[root]),
                         "properties": [{"name": "comitia:target", "value": host}]},
            "components": [components[k] for k in sorted(components)],
            "dependencies": [{"ref": ref, "dependsOn": sorted(refs[d] for d in deps)}
                             for ref, deps in sorted(edges.items())]}


def bundle(binary, output, signing_key):
    check_key(signing_key, private=True)
    if not stat.S_ISREG(binary.lstat().st_mode):
        raise ValueError("expected a regular binary")
    output.mkdir(mode=0o700)
    candidate = output / "comitia-rs"
    with binary.open("rb") as original, candidate.open("xb") as copy:
        shutil.copyfileobj(original, copy)
    bom = sbom(digest(candidate))
    (output / "sbom.cdx.json").write_text(json.dumps(bom, sort_keys=True, indent=2) + "\n")
    version = bom["metadata"]["component"]["version"]
    manifest = output / "manifest.json"
    manifest.write_bytes(inventory(output, version))
    subprocess.run(["openssl", "dgst", "-sha256", "-sign", signing_key.resolve(),
                    "-out", output / "manifest.sig", manifest], check=True, timeout=120)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--signing-key", required=True, type=Path)
    args = parser.parse_args()
    try:
        bundle(args.binary, args.output, args.signing_key)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f"bundle refused ({error})") from None
