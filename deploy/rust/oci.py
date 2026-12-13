"""Package a Comitia release or verify it before installing on Kubernetes."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
import tomllib

import bundle
import release

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
DIGEST = r"sha256:[0-9a-f]{64}"
LABEL = r"[a-z0-9](?:[a-z0-9-]*[a-z0-9])?"
REGISTRY = (rf"(?:{LABEL}(?:\.{LABEL})+(?::[1-9][0-9]*)?|{LABEL}:[1-9][0-9]*)"
            r"(?:/[a-z0-9][a-z0-9._-]*)+")


def run(*cmd, **kwargs):
    return subprocess.run(cmd, check=True, timeout=1800, **kwargs)


def output(*cmd):
    return run(*cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()


def parsed_digest(log):
    matches = re.findall(r"(?im)\bdigest:\s*(" + DIGEST + r")\b", log)
    if len(matches) != 1 or not re.fullmatch(DIGEST, matches[0]):
        raise ValueError("ambiguous registry digest")
    return matches[0]


def validate_chart(chart, version):
    data = output("helm", "show", "chart", chart)
    if not re.search(r"^name: comitia$", data, re.M) or not re.search(
            rf"^appVersion: {re.escape(version)}$", data, re.M):
        raise ValueError("application and chart versions differ")
    chart_version, = re.findall(r"^version: (.+)$", data, re.M)
    release.version_key(chart_version)
    return chart_version


def publish(image_id, chart, repo, version, chart_version):
    """Compare both remote objects with the local build before signing."""
    image = f"{repo}:{version}"
    run("docker", "tag", image_id, image)
    digest = parsed_digest(output("docker", "push", image))
    pinned = f"{repo}@{digest}"
    run("docker", "pull", pinned)
    if output("docker", "image", "inspect", "--format", "{{.Id}}", pinned) != image_id:
        raise ValueError("registry image differs from scanned image")
    prefix = f"oci://{repo}/charts"
    chart_digest = parsed_digest(output("helm", "push", chart, prefix))
    with tempfile.TemporaryDirectory() as work:
        result = output("helm", "pull", prefix + "/comitia", "--version", chart_version,
                        "--destination", work)
        if parsed_digest(result) != chart_digest or bundle.digest(Path(work) / chart.name) != bundle.digest(chart):
            raise ValueError("registry chart differs from packaged chart")
    return pinned, f"{prefix}/comitia@{chart_digest}"


def statement(root, revision, version, chart_version, image, chart_ref):
    files = [f"comitia-{chart_version}.tgz", *("client/" + f for f in bundle.FILES)]
    data = {"schema": "comitia.release.v1", "revision": revision, "version": version,
            "chart_version": chart_version, "image": image, "chart": chart_ref,
            "sha256": {name: bundle.digest(root / name) for name in files}}
    return (json.dumps(data, sort_keys=True, indent=2) + "\n").encode()


def sign(root, data, key):
    (root / "release.json").write_bytes(data)
    run("openssl", "dgst", "-sha256", "-sign", key.resolve(), "-out", root / "release.sig",
        root / "release.json")


def package(args):
    repo, root = args.repository, args.directory.resolve()
    if not re.fullmatch(REGISTRY, repo):
        raise ValueError("use registry.example.org/team/comitia without a tag")
    bundle.check_key(args.signing_key, private=True)
    revision = output("git", "-C", REPO, "rev-parse", "HEAD")
    if args.publish:
        if output("git", "-C", REPO, "status", "--porcelain"):
            raise ValueError("publish only from a clean checkout")
        run("cargo", "build", "--locked", "--release", "-p", "comitia-cli",
            "--target-dir", REPO / "target", cwd=REPO,
            env={**os.environ, "COMITIA_BUILD_REVISION": revision, "COMITIA_BUILD_DIRTY": "false"})
        provenance = release.invoke(REPO / "target/release/comitia", "version")
        if provenance["revision"] != revision or provenance["dirty"] != "false":
            raise ValueError("binary provenance does not match the reviewed checkout")
    version = tomllib.loads((REPO / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    release.version_key(version)
    binary = REPO / "target/release/comitia-rs"
    if release.invoke(binary, "version") != {"name": "comitia-rs", "version": version}:
        raise ValueError("build the release binary for this checkout")
    root.mkdir(mode=0o700)
    client = root / "client"
    bundle.bundle(binary, client, args.signing_key)
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        # Exclude untracked values and overrides from the public package.
        chart_dir = work / "helm"
        for name in output("git", "-C", HERE, "ls-files", "helm").splitlines():
            target = work / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(HERE / name, target)
        chart_version = validate_chart(chart_dir, version)
        run("helm", "package", chart_dir, "--destination", root)
        chart = root / f"comitia-{chart_version}.tgz"
        run("docker", "build", "--network=none", "-f", HERE / "Dockerfile",
            "--label", f"org.opencontainers.image.revision={revision}",
            "--label", f"org.opencontainers.image.version={version}",
            "--iidfile", work / "id", client)
        image_id = (work / "id").read_text().strip()
        if not re.fullmatch(DIGEST, image_id):
            raise ValueError("missing local image ID")
        if not args.publish:
            print(f"Packaged {chart.name} and client. Local image {image_id}. Nothing published.")
            return
        run("grype", "docker:" + image_id, "--fail-on", "high")
        pinned, chart_ref = publish(image_id, chart, repo, version, chart_version)
        sign(root, statement(root, revision, version, chart_version, pinned, chart_ref), args.signing_key)
        print(f"Signed revision {revision}\n{pinned}\n{chart_ref}")


def verify(args, work):
    """Verify a snapshot. Never parse a chart or execute a binary before verification."""
    source = args.directory
    bundle.check_key(args.trusted_key)
    if not re.fullmatch(r"[0-9a-f]{40}", args.revision):
        raise ValueError("supply the reviewed full commit hash")

    def copy(name):
        path = source / name
        if not stat.S_ISREG(path.lstat().st_mode):
            raise ValueError("expected regular files")
        shutil.copyfile(path, work / name)

    copy("release.json")
    copy("release.sig")
    run("openssl", "dgst", "-sha256", "-verify", args.trusted_key.resolve(),
        "-signature", work / "release.sig", work / "release.json", stdout=subprocess.DEVNULL)
    raw = (work / "release.json").read_bytes()
    record = json.loads(raw)
    version, chart_version = record["version"], record["chart_version"]
    release.version_key(version)
    release.version_key(chart_version)
    repo, _, digest = record["image"].partition("@")
    if not re.fullmatch(REGISTRY, repo) or not re.fullmatch(DIGEST, digest) or not re.fullmatch(
            re.escape(f"oci://{repo}/charts/comitia@") + DIGEST, record["chart"]):
        raise ValueError("expected immutable image and chart references")
    chart_name = f"comitia-{chart_version}.tgz"
    copy(chart_name)
    client = work / "client"
    client.mkdir()
    for name in bundle.FILES:
        copy("client/" + name)
    expected = statement(work, args.revision, version, chart_version, record["image"], record["chart"])
    if raw != expected or (client / "manifest.json").read_bytes() != bundle.inventory(client, version):
        raise ValueError("wrong revision or release contents")
    bundle.check_signature(client, args.trusted_key)
    chart = work / chart_name
    if validate_chart(chart, version) != chart_version:
        raise ValueError("chart version mismatch")
    return chart, record


def consume(args):
    with tempfile.TemporaryDirectory() as tmp:
        chart, record = verify(args, Path(tmp))
        if args.action == "verify":
            print(json.dumps({key: record[key] for key in ("version", "revision", "image", "chart")}))
            return
        if (not args.values.is_file() or not args.context.strip()
                or not re.fullmatch(r"[a-z][a-z0-9-]*", args.release)):
            raise ValueError("provide a local values file, valid release and explicit cluster context")
        options = [args.release, chart, "--namespace", args.namespace,
                   "--values", args.values.resolve(), "--set-string", "image=" + record["image"]]
        if args.apply:
            run("helm", "upgrade", "--install", *options, "--kube-context", args.context,
                "--atomic", "--wait", "--reset-values", "--timeout", "10m")
        else:
            run("helm", "template", *options)


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    commands = parser.add_subparsers(dest="action", required=True)
    build = commands.add_parser("package", help="Build locally, publish only with --publish", allow_abbrev=False)
    build.add_argument("--repository", required=True)
    build.add_argument("--directory", type=Path, required=True)
    build.add_argument("--signing-key", type=Path, required=True)
    build.add_argument("--publish", action="store_true", help="Push to the registry and sign the release")
    for action in ("verify", "install"):
        check = commands.add_parser(action, allow_abbrev=False)
        check.add_argument("--trusted-key", type=Path, required=True)
        check.add_argument("--revision", required=True)
        check.add_argument("--directory", type=Path, required=True)
        if action == "install":
            check.add_argument("--release", default="pilot")
            check.add_argument("--namespace", default="coordination")
            check.add_argument("--context", required=True)
            check.add_argument("--values", type=Path, required=True)
            check.add_argument("--apply", action="store_true", help="Install or upgrade. Default renders offline.")
    arguments = parser.parse_args()
    try:
        if arguments.action == "package":
            package(arguments)
        else:
            consume(arguments)
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
        raise SystemExit(f"release refused ({error})") from None
