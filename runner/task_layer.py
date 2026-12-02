"""Mount one Task's persisted upper over its Space Base and pinned image."""

import base64
import ctypes
import filecmp
import fcntl
import hashlib
import json
import os
import re
import stat
import shutil
import tempfile
from uuid import UUID, uuid4
from pathlib import Path

EMPTY_MANIFEST = '44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a'


def directory(parent, name):
    child = parent / name
    child.mkdir(mode=0o755, exist_ok=True)
    if not stat.S_ISDIR(child.lstat().st_mode):
        raise ValueError(f'expected a directory at {child}')
    return child


def mount(source, target, filesystem=None, flags=0, options=None):
    libc = ctypes.CDLL(None, use_errno=True)

    def encode(value):
        return os.fsencode(value) if value is not None else None

    if libc.mount(encode(source), encode(target), encode(filesystem), flags, encode(options)) != 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code), str(target))


def apply_patch(volume, work, cache, patch):
    """Apply committed parent changes once, before the supervisor admits a command."""
    ident = str(UUID(patch['id']))
    if not re.fullmatch('[0-9a-f]{64}', patch['digest']):
        raise ValueError('invalid patch digest')
    marker = volume / 'applied-patch'
    if marker.is_file() and marker.read_text() == ident:
        return
    source = cache / patch['digest'] / 'work'
    operations = json.loads((source / 'paths.json').read_bytes())
    for name, digest in sorted(operations.items(), key=lambda op: (op[1] is not None, -op[0].count('/'))):
        parts = name.split('/')
        if any(part in ('', '.', '..') for part in parts):
            raise ValueError('invalid patch path')
        if digest is not None and not re.fullmatch('[0-9a-f]{64}', digest):
            raise ValueError('invalid patch member')
        fd = os.open(work, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            for part in parts[:-1]:
                try:
                    child = os.open(part, os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
                except FileNotFoundError:
                    if digest is None:
                        break
                    os.mkdir(part, dir_fd=fd)
                    child = os.open(part, os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
                os.close(fd)
                fd = child
            else:
                leaf = parts[-1]
                if digest is None:
                    try:
                        os.unlink(leaf, dir_fd=fd)
                    except FileNotFoundError:
                        pass
                else:
                    try:
                        previous = os.stat(leaf, dir_fd=fd, follow_symlinks=False)
                    except FileNotFoundError:
                        previous = None
                    tmp = '.aidash-write-' + uuid4().hex
                    new = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o644, dir_fd=fd)
                    try:
                        with os.fdopen(new, 'wb') as out, (source / 'files' / digest).open('rb') as content:
                            shutil.copyfileobj(content, out, 1 << 20)
                            if previous and stat.S_ISREG(previous.st_mode):
                                os.fchown(out.fileno(), previous.st_uid, previous.st_gid)
                                # A replaced executable never gains set-id permissions.
                                os.fchmod(out.fileno(), stat.S_IMODE(previous.st_mode) & 0o777)
                            out.flush()
                            os.fsync(out.fileno())
                        try:
                            os.replace(tmp, leaf, src_dir_fd=fd, dst_dir_fd=fd)
                        except IsADirectoryError:
                            os.rmdir(leaf, dir_fd=fd)
                            os.replace(tmp, leaf, src_dir_fd=fd, dst_dir_fd=fd)
                    finally:
                        try:
                            os.unlink(tmp, dir_fd=fd)
                        except FileNotFoundError:
                            pass
                os.fsync(fd)
        finally:
            os.close(fd)
    temporary = marker.with_suffix('.tmp')
    with temporary.open('w') as out:
        out.write(ident)
        out.flush()
        os.fsync(out.fileno())
    os.replace(temporary, marker)
    fd = os.open(volume, os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def mask_image_entries(image, stage, name):
    """An inherited opaque directory exposes only restored entries over this pinned image."""
    source = image
    for part in name.split('/'):
        source = source / part
        # Image and staging directory are private to the supervisor during restore.
        # Never follow an image symlink or a restored guest symlink.
        if source.is_symlink() or not source.is_dir():
            return
    pending = [(source, stage / name)]
    while pending:
        source, restored = pending.pop()
        for child in source.iterdir():
            dest = restored / child.name
            try:
                mode = dest.lstat().st_mode
            except FileNotFoundError:
                os.mknod(dest, stat.S_IFCHR, os.makedev(0, 0))
                continue
            if stat.S_ISDIR(mode) and not child.is_symlink() and child.is_dir():
                pending.append((child, dest))


def inherited_lower(volume, cache, version, base, image_root, image_reference):
    """Recreate the parent's immutable upper inside the sandbox, off the host cache."""
    digest = version['digest']
    if not re.fullmatch('[0-9a-f]{64}', digest):
        raise ValueError('invalid inherited manifest')
    cache_root = directory(volume, 'inherited')
    image_key = hashlib.sha256(image_reference.encode()).hexdigest()
    output = cache_root / (digest + '-' + base + '-' + image_key)
    if output.exists():
        if not stat.S_ISDIR(output.lstat().st_mode):
            raise ValueError('invalid inherited directory')
        return output
    source = cache / digest / 'work'
    layout = json.loads((source / 'layout.json').read_bytes())
    for name, item in layout.items():
        parts = name.split('/')
        if any(part in ('', '.', '..') for part in parts):
            raise ValueError('invalid inherited path')
        for end in range(1, len(parts)):
            ancestor = layout.get('/'.join(parts[:end]))
            if ancestor is not None and ancestor['kind'] not in ('directory', 'opaque'):
                raise ValueError('inherited path descends through a non-directory')
    stage = Path(tempfile.mkdtemp(dir=cache_root))
    try:
        # An opaque directory must hide the image while exposing every file in
        # the effective work manifest. Seed it before restoring any guest links.
        opaque_work = {name for name, item in layout.items() if item['kind'] == 'opaque'
                       and (name == 'work' or name.startswith('work/'))}
        for name in sorted(opaque_work):
            if any(parent.as_posix() in opaque_work for parent in Path(name).parents):
                continue
            current = cache / base / name
            if current.is_dir():
                shutil.copytree(current, stage / name, dirs_exist_ok=True)
        directories = []
        for name, item in sorted(layout.items()):
            path = stage / name
            path.parent.mkdir(parents=True, exist_ok=True)
            kind = item['kind']
            if kind in ('directory', 'opaque'):
                path.mkdir(exist_ok=True)
                directories.append((path, item))
                continue
            if kind == 'file':
                blob = item['digest']
                if not re.fullmatch('[0-9a-f]{64}', blob):
                    raise ValueError('invalid inherited file digest')
                content = source / 'files' / blob
                # The work manifest includes rebases since the initial child snapshot.
                if name.startswith('work/'):
                    content = cache / base / name
                    if not content.is_file():
                        continue
                first = item.get('hardlink')
                if (first in layout and layout[first].get('kind') == 'file'
                        and layout[first].get('digest') == blob and (stage / first).is_file()
                        and (not name.startswith('work/') or
                             (cache / base / first).is_file() and
                             filecmp.cmp(content, cache / base / first, shallow=False))):
                    path.unlink(missing_ok=True)
                    os.link(stage / first, path, follow_symlinks=False)
                else:
                    shutil.copyfile(content, path)
            elif kind == 'deleted':
                if name.startswith('work/') and (cache / base / name).exists():
                    continue
                os.mknod(path, stat.S_IFCHR, os.makedev(0, 0))
                continue
            elif kind == 'symlink':
                path.symlink_to(item['symlink'])
            elif kind == 'fifo':
                os.mkfifo(path)
            else:
                raise ValueError('unsupported inherited file type')
            apply_metadata(path, item)
        # gVisor can refuse trusted.overlay.opaque on the writable filesystem.
        # A whiteout masks a missing image subtree, including in a lower layer.
        for path, item in directories:
            if item['kind'] == 'opaque':
                mask_image_entries(image_root, stage, path.relative_to(stage).as_posix())
        for path, item in reversed(directories):
            apply_metadata(path, item)
        os.rename(stage, output)
    finally:
        if stage.exists():
            shutil.rmtree(stage)
    return output


def apply_metadata(path, item):
    os.chown(path, item['uid'], item['gid'], follow_symlinks=False)
    if item['kind'] != 'symlink':
        os.chmod(path, item['mode'] & 0o7777)
        for key, value in item['xattrs'].items():
            if not key.startswith('user.') or key.startswith('user.overlay.'):
                raise ValueError('invalid inherited file attribute')
            os.setxattr(path, key, base64.b64decode(value, validate=True), follow_symlinks=False)
    os.utime(path, (item['mtime'], item['mtime']), follow_symlinks=False)


def mount_task_layer(volume, cache, image_root, digest, image, patch=None, inherited=None):
    # The bootstrap process is PID 1 for the life of the mounted overlay. An
    # offline pruner holds the same PVC directory exclusively while changing it.
    lifetime_lock = os.open(volume, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(lifetime_lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BaseException:
        os.close(lifetime_lock)
        raise
    if not re.fullmatch(r'[a-f0-9]{64}', digest):
        raise ValueError('invalid Space Base digest')
    mounts = {
        parts[4]: parts[5].split(',')
        for line in Path('/proc/self/mountinfo').read_text().splitlines()
        if len(parts := line.split()) >= 6
    }
    if 'ro' not in mounts.get(str(image_root), ()) or 'ro' not in mounts.get(str(cache), ()):
        raise ValueError('read-only image and Space Base mounts required')
    if os.environ.get('AIDASH_IMAGE_SOURCE') == 'nodeCache':
        image_root = image_root / 'rootfs'
        if not stat.S_ISDIR(image_root.lstat().st_mode):
            raise ValueError('node image cache entry unavailable')
    store = directory(volume, 'image-root')
    root = directory(store, 'rootfs')
    upper = directory(volume, 'upper')
    workdir = directory(volume, 'overlay-work')
    # The initial Space Base has no files and is shared by no other Task.
    lower = image_root if digest == EMPTY_MANIFEST else cache / digest
    if not stat.S_ISDIR(lower.lstat().st_mode):
        raise ValueError('Space Base has not been materialized')
    layers = str(image_root) if lower == image_root else f'{lower}:{image_root}'
    if inherited:
        layers = f'{inherited_lower(volume, cache, inherited, digest, image_root, image)}:{layers}'
    mount(
        'overlay', root, 'overlay', options=f'lowerdir={layers},upperdir={upper},workdir={workdir}'
    )
    work = directory(root, 'work')
    if patch:
        apply_patch(volume, work, cache, patch)
    mount(work, directory(volume, 'scratch'), flags=4096)
    # Both files live outside the guest root. The unprivileged image init may
    # supply environment values but never receives the Task PVC.
    packages = directory(directory(directory(root, 'var'), 'cache'), 'aidash-packages')
    mount('/task-packages/data', packages, flags=4096)
    # Cargo credentials, installed binaries and config stay on the Task Layer.
    cargo = directory(directory(directory(root, 'var'), 'lib'), 'aidash-cargo')
    for part in ('registry', 'git'):
        link = cargo / part
        try:
            link.symlink_to('/var/cache/aidash-packages/cargo-' + part)
        except FileExistsError:
            pass
    environment = Path('/run/aidash-image/environment.json').read_bytes()
    if len(environment) > 131072 or not isinstance(json.loads(environment), dict):
        raise ValueError('invalid execution image environment')
    (store / 'environment.json').write_bytes(environment)
    (store / 'image-identity.json').write_text(json.dumps({'image': image}))
