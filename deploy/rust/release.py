"""Stage, migrate or activate a verified Comitia binary under an operator-owned directory."""

import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory

from bundle import FILES, check_signature, digest, inventory


def version_key(version):
    parsed = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta|rc)\.(\d+))?", version, re.ASCII)
    if not parsed:
        raise ValueError("invalid version")
    major, minor, patch, stage, number = parsed.groups()
    return int(major), int(minor), int(patch), ("alpha", "beta", "rc", None).index(stage), int(number or 0)


def invoke(binary, *args):
    # Configuration and credentials are file-only during activation. Never
    # forward inherited database overrides, tracing endpoints or session tokens.
    result = subprocess.run([binary, *args], env={}, capture_output=True, timeout=600)
    if result.returncode:
        raise ValueError("candidate check or migration failed, inspect db status")
    return json.loads(result.stdout)


def verify(directory, version, trusted_key):
    binary = directory / "comitia-rs"
    manifest = directory / "manifest.json"
    signed = trusted_key is not None
    if not signed and (directory / "manifest.sig").exists():
        raise ValueError("signed release requires --trusted-key")
    files = [directory / name for name in (FILES if signed else ("comitia-rs", "manifest.json"))]
    if (not directory.is_dir() or any(not p.is_file() for p in files)
            or any(p.is_symlink() or p.stat().st_mode & 0o022 or p.stat().st_uid != os.geteuid()
                   for p in (directory, *files))):
        raise ValueError("unsafe release ownership or mode")
    if signed:
        check_signature(directory, trusted_key)
        if manifest.read_bytes() != inventory(directory, version):
            raise ValueError("signed inventory mismatch")
    elif json.loads(manifest.read_bytes()) != {"version": version, "sha256": digest(binary)}:
        raise ValueError("manifest mismatch")
    if invoke(binary, "version") != {"name": "comitia-rs", "version": version}:
        raise ValueError("wrong binary or version")
    return binary


def stage(args, tmp):
    if args.bundle:
        if not args.trusted_key or args.sha256 is not None:
            raise ValueError("signed staging requires --trusted-key and excludes --sha256")
        if args.bundle.is_symlink() or not args.bundle.is_dir():
            raise ValueError("expected a bundle directory")
        for name in FILES:
            source = args.bundle / name
            if source.is_symlink() or not source.is_file():
                raise ValueError("expected regular bundle files")
            shutil.copyfile(source, tmp / name)
            (tmp / name).chmod(0o444)
    else:
        if args.trusted_key or not args.sha256 or not re.fullmatch("[0-9a-f]{64}", args.sha256):
            raise ValueError("binary staging requires a trusted SHA256 digest")
        shutil.copyfile(args.binary, tmp / "comitia-rs")
        manifest = tmp / "manifest.json"
        manifest.write_text(json.dumps({"version": args.version, "sha256": args.sha256}))
        manifest.chmod(0o444)
    (tmp / "comitia-rs").chmod(0o555)
    verify(tmp, args.version, args.trusted_key)


def deploy(args):
    root = args.root
    if root.is_symlink() or root.stat().st_mode & 0o022 or root.stat().st_uid != os.geteuid():
        raise ValueError("use an existing, operator-owned, non-writable-by-others release root")
    key = version_key(args.version)
    if key < version_key("0.1.0-alpha.3"):
        raise ValueError("this version predates the Rust service")
    target = root / args.version
    current = root / "current"
    with (root / ".lock").open("a") as lock, TemporaryDirectory(dir=root) as work:
        fcntl.flock(lock, fcntl.LOCK_EX)
        tmp = Path(work)
        if args.action == "stage":
            if target.exists() or target.is_symlink():
                raise ValueError("version already staged")
            stage(args, tmp)
            tmp.chmod(0o755)
            tmp.rename(target)
            return
        binary = verify(target, args.version, args.trusted_key)
        if args.action == "activate" and current.is_symlink():
            if key < version_key(os.readlink(current)) and not args.allow_rollback:
                raise ValueError("rollback requires --allow-rollback and compatible database history")
        cmd = (binary, "--config", args.config)
        invoke(*cmd, "config", "validate")
        if args.action == "migrate":
            invoke(*cmd, "db", "migrate")
        status = invoke(*cmd, "db", "verify")
        if not (status.get("backend") == "postgres" and status.get("status") == "current"
                or status.get("format") == "rust" and status.get("verified") is True):
            raise ValueError("incompatible database")
        if args.action == "activate":
            if key >= version_key("0.1.0-alpha.6"):
                invoke(*cmd, "doctor")
            link = tmp / "next"
            link.symlink_to(args.version)
            os.replace(link, current)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--version", required=True)
    commands = parser.add_subparsers(dest="action", required=True)
    checks = argparse.ArgumentParser(add_help=False)
    checks.add_argument("--trusted-key", type=Path, help="independently trusted PEM signing public key")
    staging = commands.add_parser("stage", parents=[checks])
    source = staging.add_mutually_exclusive_group(required=True)
    source.add_argument("--binary", type=Path)
    source.add_argument("--bundle", type=Path)
    staging.add_argument("--sha256", help="expected binary digest from an authenticated channel")
    commands.add_parser("migrate", parents=[checks]).add_argument("--config", type=Path, required=True)
    activate = commands.add_parser("activate", parents=[checks])
    activate.add_argument("--config", type=Path, required=True)
    activate.add_argument("--allow-rollback", action="store_true")
    try:
        deploy(parser.parse_args())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f"release refused ({error})") from None
