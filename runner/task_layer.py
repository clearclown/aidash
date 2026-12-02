"""Mount one Task's persisted upper over its Space Base and pinned image."""

import ctypes
import json
import os
import re
import stat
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


def mount_task_layer(volume, cache, image_root, digest, image):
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
    mount(
        'overlay', root, 'overlay', options=f'lowerdir={layers},upperdir={upper},workdir={workdir}'
    )
    work = directory(root, 'work')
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
