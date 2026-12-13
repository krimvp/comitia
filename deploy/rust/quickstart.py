"""Install a private single-node PostgreSQL pilot, or stage it for Terraform."""
import argparse
from contextlib import contextmanager
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import selectors
import shutil
import subprocess
import tempfile
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
NAME = r"[a-z]([a-z0-9-]*[a-z0-9])?"
IMAGE = r"[a-zA-Z0-9._:/-]+@sha256:[a-f0-9]{64}"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, timeout=kwargs.pop("timeout", 90),
                          **kwargs)


def certificate(root, hostname, database=False):
    """Use separate short-lived issuers. Only the leaf key goes into Kubernetes."""
    root.mkdir(mode=0o700)
    def openssl(*args):
        run("openssl", *args, cwd=root, stderr=subprocess.PIPE)
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "90",
            "-subj", "/CN=Comitia pilot CA", "-keyout", "ca.key", "-out", "ca.crt",
            "-addext", "basicConstraints=critical,CA:TRUE")
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=Comitia",
            "-keyout", "tls.key", "-out", "tls.csr")
    san = "DNS:" + hostname + (",IP:127.0.0.1" if database else "")
    (root / "extensions").write_text(f"subjectAltName={san}\nextendedKeyUsage=serverAuth\n")
    openssl("x509", "-req", "-days", "89", "-in", "tls.csr", "-CA", "ca.crt",
            "-CAkey", "ca.key", "-CAcreateserial", "-out", "tls.crt", "-extfile", "extensions")
    (root / "ca.key").unlink()


def connection(role, password, host, ca):
    return (f"postgresql://comitia_{role}:{password}@{host}/comitia"
            f"?sslmode=verify-full&sslrootcert={quote(str(ca))}")


@contextmanager
def forward(kubectl, pod):
    # Ask kubectl to allocate an unused IPv4 loopback port.
    with subprocess.Popen([*kubectl, "port-forward", "--address", "127.0.0.1", pod, ":5432"],
                          stdout=subprocess.PIPE, text=True) as process:
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(process.stdout, selectors.EVENT_READ)
                line = process.stdout.readline() if selector.select(30) else ""
            match = re.match(r"Forwarding from (127[.]0[.]0[.]1:[0-9]+) -> 5432", line)
            if not match:
                raise SystemExit("Could not establish the PostgreSQL port forward.")
            yield match[1]
        finally:
            process.terminate()


def prepare(args, kube):
    root, name = args.directory, args.release
    pg, app = name + "-pg", name + "-comitia"
    if not args.image or not re.fullmatch(IMAGE, args.image):
        raise SystemExit("Supply --image repository@sha256:<verified digest>.")
    if not re.fullmatch(r"[1-9][0-9]*(Gi|Ti)", args.storage):
        raise SystemExit("Use a positive size in Gi or Ti.")
    values = {
        "image": args.image, "runtimeSecret": name + "-runtime",
        "tlsSecret": args.tls_secret or name + "-tls", "databaseCA": True,
        "postgresql": {"enabled": True, "storage": args.storage, "storageClass": args.storage_class},
        "imagePullSecrets": args.pull_secret,
    }
    # Never adopt an existing database or regenerate credentials over retained data.
    existing = [f"pvc/data-{pg}-0", f"statefulset/{pg}", f"deployment/{app}",
                f"secret/{pg}", f"secret/{name}-runtime"]
    if not args.tls_secret:
        existing.append(f"secret/{name}-tls")
    else:
        run(*kube, "get", "secret", args.tls_secret, "-o", "name")
    if args.identity_policy:
        if not args.identity_policy.is_file():
            raise SystemExit("Supply an existing identity policy file.")
        values["identityPolicy"] = True
    if args.identity_cidr:
        if not args.identity_policy:
            raise SystemExit("Identity egress requires --identity-policy.")
        try:
            addresses = [ipaddress.ip_network(v) for v in args.identity_cidr]
        except ValueError:
            raise SystemExit("Use network addresses with CIDR prefixes.") from None
        if any(a.prefixlen == 0 for a in addresses) or not 1 <= args.identity_port <= 65535:
            raise SystemExit("Restrict identity egress to the provider and a valid port.")
        values.update(identityCIDRs=[str(a) for a in addresses], identityPort=args.identity_port)
    if run(*kube, "get", "--ignore-not-found", "-o", "name", *existing,
           stdout=subprocess.PIPE).stdout.strip():
        raise SystemExit("Deployment, credentials or retained data already exist. Reuse the original setup.")
    if args.action == "install":
        run("helm", "template", name, HERE / "helm", "-n", args.namespace, "-f", "-",
            input=json.dumps(values), stdout=subprocess.DEVNULL)
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    (root / "values.yaml").write_text(json.dumps(values, indent=2) + "\n")
    (root / "paused.yaml").write_text(json.dumps(dict(values, maintenance=True), indent=2) + "\n")
    (root / "target.json").write_text(json.dumps([args.context, args.namespace, name]))
    server = root / "database"
    host = f"{pg}.{args.namespace}.svc"
    certificate(server, host, database=True)
    for role in ["password", "migrator", "runtime"]:
        (server / role).write_text(secrets.token_hex(32))
    (server / "url").write_text(connection("runtime", (server / "runtime").read_text(),
                                            f"{host}:5432", "/runtime/ca.crt"))
    if not args.tls_secret:
        certificate(root / "service", f"{app}.{args.namespace}.svc")
    run(*kube, "create", "secret", "generic", pg,
        *(f"--from-file={server / key}" for key in ["password", "tls.crt", "tls.key"]))
    policy = [f"--from-file=identity.toml={args.identity_policy}"] if args.identity_policy else []
    run(*kube, "create", "secret", "generic", values["runtimeSecret"],
        f"--from-file={server / 'url'}", f"--from-file={server / 'ca.crt'}", *policy)
    if not args.tls_secret:
        run(*kube, "create", "secret", "tls", values["tlsSecret"],
            f"--cert={root}/service/tls.crt", f"--key={root}/service/tls.key")


def initialize(args, kube):
    root, name = args.directory, args.release
    if root.stat().st_mode & 0o077 or root.stat().st_uid != os.getuid():
        raise SystemExit("Use a private operator-owned directory.")
    if json.loads((root / "target.json").read_text()) != [args.context, args.namespace, name]:
        raise SystemExit("Context, namespace or release differs from the original setup.")
    replicas = run(*kube, "get", "deployment", name + "-comitia", "-o",
                   "jsonpath={.spec.replicas}", stdout=subprocess.PIPE).stdout
    labels = f"app.kubernetes.io/name=comitia,app.kubernetes.io/instance={name}"
    if replicas != "0" or run(*kube, "get", "pods", "-l", labels, "-o", "name",
                              stdout=subprocess.PIPE).stdout.strip():
        raise SystemExit("Apply maintenance mode and wait for every application pod to exit.")
    pod = f"pod/{name}-pg-0"
    run(*kube, "wait", "--for=condition=Ready", pod, "--timeout=120s", timeout=135)
    server = root / "database"
    psql = [*kube, "exec", "-i", pod, "--", "psql", "-XqAt", "-v", "ON_ERROR_STOP=1",
            "-U", "postgres", "-d", "comitia"]
    def sql(statement):
        return run(*psql, input=statement, stdout=subprocess.PIPE).stdout.strip()
    system_id = sql("SELECT system_identifier FROM pg_control_system();")
    marker = server / "system-id"
    if not marker.exists() and args.action != "migrate":
        if sql("SELECT 1 FROM pg_namespace WHERE nspname='comitia';"):
            raise SystemExit("Refusing to initialize an existing database.")
        marker.write_text(system_id)
    if not system_id or not marker.exists() or marker.read_text() != system_id:
        raise SystemExit("Database identity changed. Check the retained volume before proceeding.")
    if args.action != "migrate":
        if (root / "owner.json").exists() or (server / "initialized").exists():
            raise SystemExit("Already initialized. Use migrate for an offline upgrade.")
        if not sql("SELECT 1 FROM pg_namespace WHERE nspname='comitia';"):
            sql((HERE / "roles.sql").read_text())
        for role in ["migrator", "runtime"]:
            password = (server / role).read_text()
            # psql hashes the password client-side and reads prompts over stdin.
            run(*psql, "-c", "\\password comitia_" + role, input=f"{password}\n{password}\n",
                stderr=subprocess.PIPE)

    with forward(kube, pod) as host, tempfile.TemporaryDirectory(dir=root) as work:
        def cli(role, *command, output=None):
            url = Path(work) / role
            url.write_text(connection(role, (server / role).read_text(), host, server / "ca.crt"))
            env = {"COMITIA_BOOTSTRAP_CREDENTIAL": secrets.token_hex(32)} if output else {}
            run(args.binary, "--production", "true", "--postgres-url-file", url,
                *command, env=env, stdout=output, timeout=600)
        cli("migrator", "db", "migrate")
        sql("SET ROLE comitia_migrator;\n" + (HERE / "grants.sql").read_text())
        cli("runtime", "doctor")
        if args.action != "migrate":
            with (root / "owner.json").open("x") as owner:
                cli("runtime", "bootstrap", "--name", "owner", output=owner)
            (server / "initialized").touch()
            print("Store the initial credential from owner.json privately. It expires in 24 hours.")


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["install", "prepare", "initialize", "migrate"])
    parser.add_argument("--context", required=True)
    parser.add_argument("--namespace", default="coordination")
    parser.add_argument("--release", default="pilot")
    parser.add_argument("--directory", type=Path, required=True)
    parser.add_argument("--binary", type=Path, default=HERE.parents[1] / "target/release/comitia-rs")
    parser.add_argument("--image")
    parser.add_argument("--storage", default="10Gi")
    parser.add_argument("--storage-class", default="")
    parser.add_argument("--tls-secret")
    parser.add_argument("--identity-policy", type=Path)
    parser.add_argument("--identity-cidr", action="append", default=[])
    parser.add_argument("--identity-port", type=int, default=443)
    parser.add_argument("--pull-secret", action="append", default=[])
    args = parser.parse_args()
    args.directory = args.directory.resolve()
    if args.directory.is_relative_to(HERE.parents[1]):
        parser.error("Keep the private setup directory outside this checkout.")
    if not args.context.strip() or any(not re.fullmatch(NAME, v) or len(v) > limit for v, limit in
                                       [(args.release, 53), (args.namespace, 63)]):
        parser.error("Use an explicit context and valid lowercase namespace and release names.")
    if args.action != "prepare" and not (args.binary.is_file() and os.access(args.binary, os.X_OK)):
        parser.error("Supply the matching executable with --binary.")
    tools = ["kubectl"]
    if args.action in ["prepare", "install"]:
        tools.append("openssl")
        if args.directory.exists():
            parser.error("Supply a new directory. Keep the existing credentials for recovery.")
    if args.action == "install":
        tools.append("helm")
    for tool in tools:
        if not shutil.which(tool):
            parser.error(f"Install {tool} before starting.")
    kube = ["kubectl", "--context", args.context, "-n", args.namespace]
    def helm(operation, filename):
        run("helm", operation, args.release, HERE / "helm", "--kube-context", args.context,
            "-n", args.namespace, "--wait", "--atomic", "--timeout", "10m",
            "-f", args.directory / filename, timeout=1300)
    if args.action in ["prepare", "install"]:
        prepare(args, kube)
    if args.action == "install":
        helm("install", "paused.yaml")
    if args.action != "prepare":
        initialize(args, kube)
    if args.action == "install":
        helm("upgrade", "values.yaml")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"{error.cmd[0]} failed with status {error.returncode}. Check the setup before retrying.")
