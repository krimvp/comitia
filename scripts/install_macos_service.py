#!/usr/bin/env python3
"""Install Comitia as a per-user macOS launchd service."""
import argparse
import json
import os
from pathlib import Path
import plistlib
import re
import secrets
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import comitia_install as local  # noqa: E402
import install_linux_service as harness_install  # noqa: E402

LABELS = ('com.comitia.server', 'com.comitia.viewer')

def service_configs(root, port, viewer_port):
    configs = [
        {'Label': LABELS[0], 'ProgramArguments': [str(root/'bin/comitia'), '--db', str(root/'data/comitia.db'), 'serve', '--listen', f'127.0.0.1:{port}'],
         'EnvironmentVariables': dict.fromkeys(('COMITIA_SERVER_URL', 'COMITIA_CREDENTIAL', 'COMITIA_BOOTSTRAP_CREDENTIAL'), '')},
        {'Label': LABELS[1], 'ProgramArguments': ['/usr/bin/python3', str(root/'viewer/serve.py'), '--port', str(viewer_port), '--upstream', f'http://127.0.0.1:{port}', '--credential-file', str(root/'credentials/viewer.json'), '--launch-key-file', str(root/'credentials/viewer-launch-key')]}
    ]
    for config in configs:
        label = config['Label']
        config.update(RunAtLoad=True, KeepAlive=True, ThrottleInterval=5, WorkingDirectory=str(root),
                      Umask=0o077, StandardOutPath=str(root/'logs'/f'{label}.out.log'),
                      StandardErrorPath=str(root/'logs'/f'{label}.err.log'))
    return configs

def managed_links(root):
    client = root/'bin/comitia-local'
    return {'comitia': client, 'comitia-local': client, 'comitia-viewer': root/'bin/comitia-viewer'}

def owns_service(path, root, label, port):
    if not path.exists() or port is None:
        return False
    config = plistlib.loads(path.read_bytes())
    return owns_arguments(config.get('ProgramArguments', []), root, label, port)

def owns_arguments(args, root, label, port):
    if label == 'com.comitia.server':
        return args == [str(root/'bin/comitia'), '--db', str(root/'data/comitia.db'),
                        'serve', '--listen', f'127.0.0.1:{port}']
    return (len(args) > 4 and args[:2] == ['/usr/bin/python3', str(root/'viewer/serve.py')]
            and args[2:4] == ['--port', str(port)])

def running_service(root, label, port):
    result = subprocess.run(['launchctl', 'print', f'gui/{os.getuid()}/{label}'], capture_output=True, text=True)
    if result.returncode or not re.search(r'^\s*state = running\s*$', result.stdout, re.M):
        return False
    pid = re.search(r'^\s*pid = ([1-9][0-9]*)\s*$', result.stdout, re.M)
    arguments = re.search(r'^\s*arguments = \{\n(.*?)^\s*\}', result.stdout, re.M | re.S)
    # Read the loaded job, not the plist rewritten by an interrupted installation.
    return bool(pid and arguments and owns_arguments(
        [line.strip() for line in arguments[1].splitlines()], root, label, port))

def launchctl(failed, *command):
    try:
        subprocess.run(['launchctl', *command], check=True)
        return True
    except (OSError, subprocess.CalledProcessError):
        failed.append(' '.join(['launchctl', *command]))
        return False

def remove_service(root, home, config, port, retained, failed):
    """Stop and remove a generated plist; keep changed plists and jobs that could not be stopped."""
    domain = f'gui/{os.getuid()}'
    label = config['Label']
    path = home/'Library/LaunchAgents'/f'{label}.plist'
    if not path.exists():
        return
    if not owns_service(path, root, label, port):
        retained.append(str(path))
        return
    if not launchctl(failed, 'disable', f'{domain}/{label}'):
        retained.append(str(path))
        return
    loaded = subprocess.run(['launchctl', 'print', f'{domain}/{label}'], capture_output=True).returncode == 0
    if loaded and not launchctl(failed, 'bootout', f'{domain}/{label}'):
        retained.append(str(path))
        return
    current = plistlib.loads(path.read_bytes())
    forms = [config, {k: v for k, v in config.items() if k != 'EnvironmentVariables'}]
    if label == LABELS[1]:
        # Viewer plists before the scoped launcher used the owner credential.
        arguments = config['ProgramArguments'][:-4] + ['--credential-file', str(root/'credentials/owner.json')]
        forms.append({**config, 'ProgramArguments': arguments})
    if current in forms:
        path.unlink()
    else:
        retained.append(str(path))

def unlink_managed(link, target, retained):
    if link.is_symlink() and link.resolve() == target.resolve():
        link.unlink()
    elif link.exists() or link.is_symlink():
        retained.append(str(link))

@local.locked_installation(0)
def uninstall(root, home):
    """Returns (retained paths, failed launchctl commands); harnesses are removed either way."""
    retained, failed = [], []
    port, viewer_port = local.saved_port(root), local.saved_port(root, 'viewer_url')
    for config, service_port in zip(service_configs(root, port, viewer_port), (port, viewer_port)):
        remove_service(root, home, config, service_port, retained, failed)
    for name, target in managed_links(root).items():
        unlink_managed(home/'.local/bin'/name, target, retained)
    retained.extend(local.remove_harnesses(root, home))
    return retained, failed

def remove_viewer(root, home, run, owner):
    """Remove a viewer from an earlier install; returns where its credentials were archived, if anywhere."""
    retained, failed = [], []
    viewer_port = local.saved_port(root, 'viewer_url')
    remove_service(root, home, service_configs(root, local.saved_port(root), viewer_port)[1], viewer_port, retained, failed)
    # Another comitia-viewer command was never this installation's; leave it alone.
    unlink_managed(home/'.local/bin/comitia-viewer', root/'bin/comitia-viewer', [])
    if retained or failed:
        raise RuntimeError('Could not remove the existing world viewer ('+', '.join(retained+failed)+
                           '); review the retained installation.')
    (root/'bin/comitia-viewer').unlink(missing_ok=True)
    shutil.rmtree(root/'viewer', ignore_errors=True)
    credential, key = root/'credentials/viewer.json', root/'credentials/viewer-launch-key'
    if not (credential.exists() or key.exists()):
        return None
    if credential.exists():
        # Revocation is idempotent. Keep the credential for repair on failure.
        run('revoke', '--session-id', json.loads(credential.read_text())['credential']['Session']['ID'],
            token=local.token(owner))
    archive = root/'backups'/('viewer-'+secrets.token_hex(8))
    archive.mkdir(parents=True, mode=0o700)
    for path in (credential, key):
        if path.exists():
            os.replace(path, archive/path.name)
    return archive

def main(argv):
    if argv and argv[0] == 'add-harness':
        if sys.platform != 'darwin':
            raise SystemExit('This installer requires macOS.')
        args = harness_install.parser().parse_args(argv)
        root = Path.home()/'Library/Application Support/Comitia'
        if not (root/'local-context.json').exists():
            raise SystemExit(f'No installation in {root}; run the installer first.')
        return harness_install.connect_harness(args, root, Path.home())
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, help='Use an already built Comitia binary')
    parser.add_argument('--port', type=int, help='Server port (default: saved port, or 8080)')
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument('--uninstall', action='store_true', help='Stop/disable and remove managed integration; keep data and credentials')
    actions.add_argument('--rotate-credentials', action='store_true', help='Replace owner and local harness credentials before expiry')
    parser.add_argument('--owner-credential', type=Path, help='Another active admin credential for rotation')
    parser.add_argument('--revoke-old', action='store_true', help='Revoke old sessions and descendants after rotation')
    args = parser.parse_args(argv)
    if sys.platform != 'darwin':
        parser.error('This installer requires macOS.')
    repo = Path(__file__).resolve().parent.parent
    root = Path.home() / 'Library/Application Support/Comitia'
    if args.uninstall:
        retained, failed = uninstall(root, Path.home())
        print(f'Removed managed integration. Data, credentials and backups remain in {root}. Restart agent sessions.')
        if retained:
            print('Retained changed/unrelated entries for manual review: '+', '.join(retained))
        if failed:
            raise SystemExit('Could not run: '+'; '.join(failed)+'. The services may still be running: '
                             'stop them from a logged-in GUI session, then rerun --uninstall.')
        return
    if args.rotate_credentials:
        archive = local.rotate_credentials(root, local.runner(root/'bin/comitia', root/'data/comitia.db'),
                                           args.owner_credential, args.revoke_old)
        print(f'Rotated local credentials. Originals: {archive}. Restart agent sessions.')
        raise SystemExit(0)
    if args.owner_credential or args.revoke_old:
        parser.error('--owner-credential and --revoke-old require --rotate-credentials')
    with local.installation_lock(root):
        args.port = local.installation_port(root, args.port, 8080)
        launch_dir = Path.home() / 'Library/LaunchAgents'
        domain = f'gui/{os.getuid()}'
        label = LABELS[0]
        owned = (args.port == local.saved_port(root) and
                 owns_service(launch_dir/f'{label}.plist', root, label, args.port) and
                 running_service(root, label, args.port))
        local.preflight_port(args.port, owned)
        local_bin = Path.home()/'.local/bin'
        for name, target in managed_links(root).items():
            if name == 'comitia-viewer':
                continue
            link = local_bin/name
            if (link.exists() or link.is_symlink()) and not (link.is_symlink() and link.resolve() == target.resolve()):
                raise RuntimeError(f'Refusing to replace an unrelated command: {link}')
        for directory in (root, root/'bin', root/'data', root/'credentials', root/'logs', launch_dir):
            directory.mkdir(parents=True, exist_ok=True)
            if directory != launch_dir:
                directory.chmod(0o700)
        database = root/'data/comitia.db'
        binary = local.install_binary(root, args.binary)
        run = local.runner(binary, database)
        context = local.bootstrap(run, root, database)
        owner = root/'credentials/owner.json'
        archived = remove_viewer(root, Path.home(), run, owner)
        local.validate_install(run, root, context['context_id'])
        context['server_url'] = f'http://127.0.0.1:{args.port}'
        local.write_text(root/'local-context.json', json.dumps(context, indent=2)+'\n', mode=0o600)
        wrapper = root/'bin/comitia-client'
        shutil.copy2(repo/'scripts/comitia_client.py', wrapper)
        wrapper.chmod(0o700)
        local.install_skill(root, root/'skills/comitia')
        table = local.harnesses(root)
        names = harness_install.default_harnesses(root, Path.home())
        for name in names:
            local.add_harness(name, table[name], root, Path.home(), run)
        # Install a stable entry point on the user's existing local-bin PATH.
        client = root/'bin/comitia-local'
        shutil.copy2(repo/'scripts/comitia_local.py', client)
        client.chmod(0o700)
        shutil.copy2(repo/'docs/local-sessions.md', root/'LOCAL-SESSIONS.md')
        (root/'LOCAL-SESSIONS.md').chmod(0o600)
        local_bin.mkdir(parents=True, exist_ok=True)
        for name in ('comitia', 'comitia-local'):
            link = local_bin/name
            if link.is_symlink() and link.resolve() == client:
                continue
            if link.exists() or link.is_symlink():
                raise RuntimeError(f'Refusing to replace an unrelated command: {link}')
            link.symlink_to(client)
        urls = {'server_url': f'http://127.0.0.1:{args.port}'}
        service_config = root/'service.json'
        service_config.write_text(json.dumps(urls, indent=2)+'\n')
        service_config.chmod(0o600)
        config = service_configs(root, args.port, None)[0]
        path = launch_dir/f'{label}.plist'
        with path.open('wb') as stream:
            plistlib.dump(config, stream)
        path.chmod(0o600)
        subprocess.run(['plutil', '-lint', str(path)], check=True, capture_output=True)
        subprocess.run(['launchctl', 'bootout', f'{domain}/{label}'], capture_output=True)
        subprocess.run(['launchctl', 'enable', f'{domain}/{label}'], check=True)
        subprocess.run(['launchctl', 'bootstrap', domain, str(path)], check=True)
        print(f'Comitia server: http://127.0.0.1:{args.port}')
        if archived:
            print(f'Removed the legacy viewer. Its credentials moved to {archived}.')
        print(f'Data: {database}')
        print(f'Owner expiry: {local.expires_at(owner).isoformat()}; rotate before expiry with --rotate-credentials.')
        print('Installed services start at login and restart automatically after exit.')
        print('Connected harnesses: '+(', '.join(names) or 'none')+'. Restart their sessions to load Comitia.')

if __name__ == '__main__':
    try:
        main(sys.argv[1:])
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f'error: {error}')
