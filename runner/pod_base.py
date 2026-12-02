"""Stable Execution Pod startup and privilege reduction."""
import ctypes
import os

# Linux capability numbers; Docker requires these, normal commands must never
# regain them even through setuid binaries or file capabilities.
_BLOCKED = (12, 13, 18, 21)  # NET_ADMIN, NET_RAW, SYS_CHROOT, SYS_ADMIN
_PR_SET_DUMPABLE = 4
_PR_CAPBSET_DROP = 24
_PR_SET_NO_NEW_PRIVS = 38
_PR_CAP_AMBIENT = 47
_PR_CAP_AMBIENT_CLEAR_ALL = 4
_CAP_VERSION_3 = 0x20080522
SCRATCH_ROOT = '/scratch-system/scratch'


class _Header(ctypes.Structure):
    _fields_ = [('version', ctypes.c_uint32), ('pid', ctypes.c_int)]


class _Data(ctypes.Structure):
    _fields_ = [('effective', ctypes.c_uint32), ('permitted', ctypes.c_uint32),
                ('inheritable', ctypes.c_uint32)]



def drop_user_capabilities(docker_enabled):
    """Permanently reduce this process only; call after forking bootstrap."""
    if type(docker_enabled) is not bool:
        raise ValueError('docker_enabled must be a boolean')
    libc = ctypes.CDLL(None, use_errno=True)

    def check(result):
        if result != 0:
            code = ctypes.get_errno()
            raise OSError(code, os.strerror(code))

    if not docker_enabled:
        # Removing a capability from the bounding set requires CAP_SETPCAP,
        # which must still be effective while this loop executes.
        for capability in _BLOCKED:
            check(libc.prctl(_PR_CAPBSET_DROP, capability, 0, 0, 0))
        header, data = _Header(_CAP_VERSION_3, 0), (_Data * 2)()
        check(libc.capget(ctypes.byref(header), ctypes.byref(data)))
        for capability in _BLOCKED:
            item, bit = data[capability // 32], 1 << (capability % 32)
            item.effective &= ~bit
            item.permitted &= ~bit
            item.inheritable &= ~bit
        check(libc.capset(ctypes.byref(header), ctypes.byref(data)))
        check(libc.prctl(_PR_CAP_AMBIENT, _PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0))
    check(libc.prctl(_PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))


def validate_system_root(root):
    """Reject attacker-controlled links in the privileged chroot path."""
    import stat
    root = os.path.abspath(root)
    if root == '/' or os.path.realpath(root) == '/':
        raise ValueError('system root cannot be the container root')
    for path in (os.path.dirname(root), root):
        if not stat.S_ISDIR(os.lstat(path).st_mode):
            raise ValueError('system root must be a directory without symlinks')


def enter_user_root(root, cwd, docker_enabled):
    if not isinstance(cwd, str):
        raise ValueError('cwd is required')
    if cwd.startswith('/') or '..' in cwd.split('/'):
        raise ValueError('cwd must be relative to /work')
    validate_system_root(root)
    import resource
    process_limit = int(os.environ['AIDASH_PROCESS_LIMIT'])
    if process_limit < 32:
        raise ValueError('invalid guest process ceiling')
    resource.setrlimit(resource.RLIMIT_NPROC, (process_limit, process_limit))
    os.chroot(root)
    enter_working_directory('/work', cwd)
    drop_user_capabilities(docker_enabled)
    if 'AIDASH_POD_PLACEMENT' in os.environ:
        os.environ.update(package_environment())


def enter_working_directory(root, cwd):
    """Create Aidash's working folders without following replaced directory links."""
    import uuid

    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    parts = cwd.split('/')
    task_directory = False
    if len(parts) == 2 and parts[0] in ('threads', 'duties'):
        try:
            task_directory = str(uuid.UUID(parts[1])) == parts[1]
        except ValueError:
            pass

    directory = os.open(root, flags)
    try:
        try:
            os.mkdir('shared', dir_fd=directory)
        except FileExistsError:
            pass
        if task_directory:
            for part in parts:
                try:
                    os.mkdir(part, dir_fd=directory)
                except FileExistsError:
                    pass
                child = os.open(part, flags, dir_fd=directory)
                os.close(directory)
                directory = child
            os.fchdir(directory)
        else:
            target = os.path.realpath(os.path.join(root, cwd))
            if os.path.commonpath([root, target]) != root:
                raise ValueError('cwd must resolve beneath /work')
            os.chdir(target)
    finally:
        os.close(directory)


def save_image_environment(store, environ):
    """Capture image-provided environment outside the guest filesystem."""
    import json
    import uuid
    from pathlib import Path
    store = Path(store)
    values = {key: value for key, value in environ.items()
              if not key.startswith(('AIDASH_', 'KUBERNETES_')) and key != 'HOSTNAME'}
    data = json.dumps(values, separators=(',', ':')).encode()
    if len(data) > 131072:
        raise ValueError('image environment exceeds the limit')
    temporary = store / ('environment.' + uuid.uuid4().hex + '.new')
    try:
        fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, 'wb') as file:
            file.write(data)
            file.flush()
            os.fsync(file.fileno())
        os.replace(temporary, store / 'environment.json')
    finally:
        temporary.unlink(missing_ok=True)


def package_environment():
    root = '/var/cache/aidash-packages'
    return {'PIP_CACHE_DIR': root + '/pip', 'UV_CACHE_DIR': root + '/uv',
            'npm_config_cache': root + '/npm', 'YARN_CACHE_FOLDER': root + '/yarn',
            'npm_config_store_dir': root + '/pnpm', 'CARGO_HOME': '/var/lib/aidash-cargo',
            'GOMODCACHE': root + '/go-mod'}


def image_environment(root):
    import json
    fd = os.open(os.path.join(os.path.dirname(root), 'environment.json'), os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, 'rb') as file:
        data = file.read(131073)
    if len(data) > 131072:
        raise ValueError('image environment exceeds the limit')
    values = json.loads(data)
    if not isinstance(values, dict) or any(not isinstance(k, str) or not isinstance(v, str)
            or not k or '=' in k or '\x00' in k or '\x00' in v for k, v in values.items()):
        raise ValueError('invalid image environment')
    environment = {key: value for key, value in values.items()
                   if not key.startswith(('AIDASH_', 'KUBERNETES_')) and key not in
                   ('HTTP_PROXY', 'HTTPS_PROXY', 'http_proxy', 'https_proxy', 'NODE_USE_ENV_PROXY')}
    for key in ('HTTP_PROXY', 'HTTPS_PROXY', 'http_proxy', 'https_proxy', 'NO_PROXY', 'no_proxy'):
        if key in os.environ:
            environment[key] = os.environ[key]
    if 'HTTPS_PROXY' in os.environ:
        environment['NODE_USE_ENV_PROXY'] = '1'
    if 'AIDASH_POD_PLACEMENT' in os.environ:
        environment.update(package_environment())
    return environment


def chroot_command(root, cwd, argv, docker_enabled):
    """Enter the persistent system root and permanently reduce user authority."""
    if not argv:
        raise ValueError('command is required')
    validate_system_root(root)
    environment = image_environment(root)
    enter_user_root(root, cwd, docker_enabled)
    os.execvpe(argv[0], argv, environment)



def mount_rootfs(docker_enabled):
    """Bind runtime mounts into the persisted root before starting commands."""
    import stat

    root = '/scratch-system/image-root/rootfs'
    validate_system_root(root)
    libc = ctypes.CDLL(None, use_errno=True)
    runtime = root
    for component in ('run', 'aidash'):
        runtime = os.path.join(runtime, component)
        try:
            os.mkdir(runtime, 0o700)
        except FileExistsError:
            pass
        if not stat.S_ISDIR(os.lstat(runtime).st_mode):
            raise ValueError('Python session directory must not be a symlink')
    # The Scratch Space appears at both /scratch and /work, so shell commands
    # and the file tools see the same files whichever path a model uses.
    mounts = [('/proc', 'proc'), ('/dev', 'dev'), ('/tmp', 'tmp'),
              (SCRATCH_ROOT, 'scratch'), (SCRATCH_ROOT, 'work'),
              ('/.aidash-helpers', '.aidash-helpers')]
    if docker_enabled:
        mounts.append(('/docker-storage', 'var/lib/docker'))
    for source, relative in mounts:
        target = root
        for component in relative.split('/'):
            target = os.path.join(target, component)
            try:
                os.mkdir(target, 0o755)
            except FileExistsError:
                pass
            if not stat.S_ISDIR(os.lstat(target).st_mode):
                raise ValueError('mount target must be a directory: ' + target)
        # /dev contains the nested devpts mount; a plain bind omits it.
        flags = 4096 | (16384 if source in ('/dev', '/proc') else 0)  # MS_BIND | MS_REC
        if libc.mount(os.fsencode(source), os.fsencode(target), None, flags, None) != 0:
            code = ctypes.get_errno()
            raise OSError(code, os.strerror(code), target)



OPERATION_DIRECTORY = '/scratch-system/operations'
OUTPUT_DIRECTORY = '/scratch-system/operation-output'
BOOTSTRAP_READY_PATH = '/scratch-system/operations/.bootstrap-ready'
BOOTSTRAP_TRACKER_PATH = '/scratch-system/change-tracker.json'


def bootstrap_ready():
    uid = os.environ.get('AIDASH_POD_UID', '')
    if not uid or len(uid.encode('utf-8')) > 256:
        return False
    try:
        fd = os.open(BOOTSTRAP_READY_PATH, os.O_RDONLY | os.O_NOFOLLOW)
        with os.fdopen(fd, 'rb') as file:
            return file.read(257) == uid.encode('utf-8')
    except OSError:
        return False


def bootstrap():
    import resource
    import signal
    from pathlib import Path
    uid = os.environ.get('AIDASH_POD_UID', '')
    if not uid or len(uid.encode('utf-8')) > 256:
        raise ValueError('invalid Execution Pod UID')
    Path(BOOTSTRAP_READY_PATH).unlink(missing_ok=True)
    process_limit = int(os.environ['AIDASH_PROCESS_LIMIT'])
    if process_limit < 32:
        raise ValueError('invalid guest process ceiling')
    resource.setrlimit(resource.RLIMIT_NPROC, (process_limit, process_limit))
    import shutil
    output = Path(OUTPUT_DIRECTORY)
    try:
        if output.is_symlink():
            output.unlink()
        elif output.exists():
            shutil.rmtree(output)
        output.mkdir(mode=0o700)
    except OSError:
        pass
    if 'AIDASH_POD_PLACEMENT' in os.environ:
        import json
        import runpy
        import time
        while not Path(TASK_BINDING).is_file():
            time.sleep(.1)
        layer = runpy.run_path('/.aidash-helpers/task_layer.py')
        layer['mount_task_layer'](Path('/scratch-system'), Path('/space-base'), Path('/task-image'),
                                  json.loads(Path(TASK_BINDING).read_bytes())['base_manifest'], os.environ['AIDASH_IMAGE_ID'],
                                  json.loads(Path(TASK_BINDING).read_bytes()).get('patch'),
                                  json.loads(Path(TASK_BINDING).read_bytes()).get('inherited'))
    mount_rootfs(os.environ.get('AIDASH_DOCKER_ENABLED') == 'true')
    Path(BOOTSTRAP_TRACKER_PATH).unlink(missing_ok=True)
    fd = os.open(BOOTSTRAP_READY_PATH, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, 'wb') as file:
        file.write(uid.encode('utf-8'))
    if os.getpid() == 1:
        signal.signal(signal.SIGCHLD, signal.SIG_IGN)
    while True:
        signal.pause()



TASK_BINDING = '/scratch-system/operations/.task-placement'


def claim_task(value):
    import json
    import tempfile
    from pathlib import Path
    identity = json.loads(os.environ['AIDASH_POD_PLACEMENT'])
    if any(value.get(k) != v for k, v in identity.items()) or not value.get('task_id') or not value.get('task_generation'):
        raise ValueError('Task placement does not match the Pod')
    path = Path(TASK_BINDING)
    with tempfile.NamedTemporaryFile(dir=path.parent) as tmp:
        tmp.write(json.dumps(value).encode())
        tmp.flush()
        try:
            os.link(tmp.name, path)
        except FileExistsError:
            if json.loads(path.read_bytes()) != value:
                raise ValueError('Task Pod already belongs to a different generation') from None


if __name__ == '__main__':
    import sys
    from pathlib import Path
    if sys.argv[1:] == ['bootstrap']:
        bootstrap()
    elif sys.argv[1:] == ['ready']:
        raise SystemExit(0 if bootstrap_ready() else 1)
    elif sys.argv[1:] == ['checkpoint-layer']:
        import runpy
        runpy.run_path('/.aidash-helpers/layer_checkpoint.py', run_name='__main__')
    elif len(sys.argv) == 3 and sys.argv[1] == 'claim-task':
        import json
        claim_task(json.loads(sys.argv[2]))
    elif len(sys.argv) >= 5 and sys.argv[1] == 'fenced-exec':
        import json
        import time
        if time.time() >= int(sys.argv[3]) or json.loads(sys.argv[2]) != json.loads(Path(TASK_BINDING).read_bytes()):
            raise SystemExit('stale Task Pod generation')
        os.execvp(sys.argv[4], sys.argv[4:])
    elif sys.argv[1:] == ['image-environment']:
        save_image_environment('/run/aidash-image', os.environ)
    elif len(sys.argv) >= 6 and sys.argv[1] == 'chroot' and sys.argv[2] in ('docker', 'normal'):
        chroot_command(sys.argv[3], sys.argv[4], sys.argv[5:], sys.argv[2] == 'docker')
    else:
        raise SystemExit('invalid Pod base operation')
