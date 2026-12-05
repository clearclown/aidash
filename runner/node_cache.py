"""Trusted node-local cache of immutable guest images and per-Space Base versions."""

import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
from uuid import UUID


class CacheFull(Exception):
    pass


def digest(value):
    if not isinstance(value, str) or re.fullmatch('[a-f0-9]{64}', value) is None:
        raise ValueError('invalid content digest')
    return value


def space_id(value):
    if str(UUID(value)) != value:
        raise ValueError('invalid Scratch Space id')
    return value


def manifest_files(data, version):
    if hashlib.sha256(data).hexdigest() != digest(version):
        raise ValueError('Space Base manifest digest mismatch')
    paths = json.loads(data)
    if not isinstance(paths, dict):
        raise ValueError('invalid Space Base manifest')
    for path, blob in paths.items():
        parts = path.split('/')
        if (
            any(p in ('', '.', '..') for p in parts)
            or '\\' in path
            or any(ord(c) < 32 or ord(c) == 127 for c in path)
            or any('/'.join(parts[:n]) in paths for n in range(1, len(parts)))
        ):
            raise ValueError('invalid Space Base path')
        digest(blob)
    return paths


class NodeCache:
    def __init__(self, root, limit, kubelet_pods=None):
        self.root = Path(root)
        self.limit = limit
        self.kubelet_pods = kubelet_pods
        self.root.mkdir(mode=0o755, parents=True, exist_ok=True)

    @contextlib.contextmanager
    def lock(self):
        with (self.root / '.lock').open('ab') as file:
            fcntl.flock(file, fcntl.LOCK_EX)
            self.recover()
            yield

    def recover(self):
        from runner_journal import save

        for name in ('.evicted', '.installing'):
            abandoned = self.root / name
            if abandoned.exists():
                shutil.rmtree(abandoned)
        pending = self.root / '.install.json'
        if pending.exists():
            row = json.loads(pending.read_bytes())
            if (self.root / row['path']).is_dir():
                marker = hashlib.sha256(row['path'].encode()).hexdigest() + '.json'
                save(self.root / 'metadata' / marker, row)
            pending.unlink()

    def entries(self):
        for marker in (self.root / 'metadata').glob('*.json'):
            row = json.loads(marker.read_bytes())
            path = self.root / row['path']
            if path.is_dir():
                yield marker, path, row
            else:
                marker.unlink()

    def reserve(self, size, pinned, *, free_bytes=0):
        from runner_journal import save

        for record in (self.root / 'pins').glob('*.json'):
            # Kubelet removes the Pod directory after tearing down its mounts.
            refs = json.loads(record.read_bytes())
            if self.kubelet_pods and not (self.kubelet_pods / space_id(record.stem)).exists():
                for ref in refs:
                    if ref.startswith('packages/'):
                        marker = (
                            self.root
                            / 'metadata'
                            / (hashlib.sha256(ref.encode()).hexdigest() + '.json')
                        )
                        if marker.is_file():
                            row = json.loads(marker.read_bytes())
                            row['used_at'] = time.time()
                            save(marker, row)
                record.unlink()
                continue
            pinned.update(refs)
        rows = sorted(
            self.entries(),
            key=lambda entry: (not entry[2]['path'].startswith('packages/'), entry[2]['used_at']),
        )
        # Unlike the immutable lowers, package trees grow while Pods use them.
        for _, path, row in rows:
            if row['path'].startswith('packages/'):
                row['size'] = allocated_bytes(path)
        total = sum(row['size'] for _, _, row in rows)
        filesystem = os.statvfs(self.root)
        needed = max(
            size + total - self.limit, free_bytes - filesystem.f_bavail * filesystem.f_frsize
        )
        for marker, path, row in rows:
            if needed <= 0:
                break
            if row['path'] in pinned:
                continue
            trash = self.root / '.evicted'
            if trash.exists():
                shutil.rmtree(trash)
            os.rename(path, trash)
            marker.unlink()
            shutil.rmtree(trash)
            needed -= row['size']
        if needed > 0:
            raise CacheFull('node cache full')

    def pin(self, request):
        from runner_journal import save

        uid = space_id(request['uid'])
        space = space_id(request['space'])
        package = f'packages/{space}/data'
        with self.lock():
            if not (self.kubelet_pods / uid).is_dir():
                raise ValueError('Pod cache pin requires a local kubelet Pod directory')
            refs = [f'spaces/{space}/{digest(request["version"])}', package]
            for key in ('patch_version', 'inherited_version'):
                if key in request:
                    refs.append(f'spaces/{space}/{digest(request[key])}')
            if request['source'] == 'nodeCache':
                refs.append(
                    'images/' + digest(request['image'].rsplit('@sha256:', 1)[1]) + '/rootfs'
                )
            # Leave room for the pin and package metadata on a full cache filesystem.
            self.reserve(0, set(refs), free_bytes=4 * os.statvfs(self.root).f_frsize)
            pins = self.root / 'pins'
            pins.mkdir(mode=0o700, exist_ok=True)
            save(pins / (uid + '.json'), refs)
            tree = self.root / package
            tree.mkdir(parents=True, exist_ok=True)
            for name in ('cargo-registry', 'cargo-git'):
                try:
                    (tree / name).mkdir()
                except FileExistsError:
                    pass
            metadata = self.root / 'metadata'
            metadata.mkdir(exist_ok=True)
            marker = metadata / (hashlib.sha256(package.encode()).hexdigest() + '.json')
            save(marker, {'path': package, 'size': 0, 'used_at': time.time()})
            self.reserve(0, set())

    def install(self, relative, fill, pinned):
        target = self.root / relative
        metadata = self.root / 'metadata'
        metadata.mkdir(exist_ok=True)
        marker = metadata / (hashlib.sha256(relative.encode()).hexdigest() + '.json')
        from runner_journal import save, sync_directory

        with self.lock():
            staging = self.root / '.installing'
            pending = self.root / '.install.json'
            if marker.exists() and target.is_dir():
                record = json.loads(marker.read_bytes())
            else:
                target.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
                staging.mkdir(mode=0o755)
                try:
                    fill(staging)
                    size = allocated_bytes(staging)
                    self.reserve(size, pinned)
                    record = {'path': relative, 'size': size, 'used_at': time.time()}
                    save(pending, record)
                    os.rename(staging, target)
                    sync_directory(target.parent)
                finally:
                    if staging.exists():
                        shutil.rmtree(staging)
            record['used_at'] = time.time()
            save(marker, record)
            pending.unlink(missing_ok=True)
        return target

    def image(self, reference, pinned):
        if (
            not isinstance(reference, str)
            or reference.startswith('-')
            or '@sha256:' not in reference
        ):
            raise ValueError('digest-pinned image required')
        image_digest = digest(reference.rsplit('@sha256:', 1)[1])

        def extract(target):
            ctr = os.environ.get('AIDASH_CTR_BINARY', '/usr/bin/ctr')
            # The node-wide cache lock gives the guard exclusive use of this mount.
            # Recover it after a guard restart before opening a different image.
            source = self.root / '.image-source'
            source.mkdir(mode=0o700, exist_ok=True)
            host = ['/usr/bin/nsenter', '--target', '1', '--mount', '--root', '--wd=/']
            cmd = [*host, ctr, '--namespace', 'k8s.io', 'images']
            mounted = subprocess.run([*host, 'mountpoint', '-q', '--', str(source)], check=False)
            if mounted.returncode == 0:
                subprocess.run([*cmd, 'unmount', str(source)], check=True, stdout=sys.stderr)
            subprocess.run([*cmd, 'mount', reference, str(source)], check=True, stdout=sys.stderr)
            try:
                size = allocated_bytes(source, host)
                self.reserve(size, pinned, free_bytes=size)
                copied = subprocess.run(
                    [*host, 'cp', '-a', '--', str(source) + '/.', str(target)],
                    stderr=subprocess.PIPE,
                    env=dict(os.environ, LC_ALL='C'),
                    check=False,
                )
                if copied.returncode:
                    if (
                        b'No space left on device' in copied.stderr
                        or b'Disk quota exceeded' in copied.stderr
                    ):
                        raise CacheFull('node cache full')
                    copied.check_returncode()
            finally:
                subprocess.run([*cmd, 'unmount', str(source)], check=True, stdout=sys.stderr)

        return self.install(f'images/{image_digest}/rootfs', extract, pinned)

    def space(self, space, version, data, read, pinned):
        paths = manifest_files(data, version)

        def extract(target):
            work = target / 'work'
            work.mkdir()
            consumed = 0
            for name, file_digest in paths.items():
                path = work / name
                path.parent.mkdir(parents=True, exist_ok=True)
                checksum = hashlib.sha256()
                with read(file_digest) as source, path.open('xb') as out:
                    size = getattr(source, 'remaining', None)
                    if size is not None:
                        self.reserve(consumed + size, pinned, free_bytes=size)
                    while chunk := source.read(1 << 20):
                        consumed += len(chunk)
                        if size is None:
                            self.reserve(consumed, pinned, free_bytes=len(chunk))
                        out.write(chunk)
                        checksum.update(chunk)
                if checksum.hexdigest() != file_digest:
                    raise ValueError('Space Base file digest mismatch')

        return self.install(f'spaces/{space_id(space)}/{digest(version)}', extract, pinned)


def allocated_bytes(path, prefix=()):
    # du uses allocated blocks, counts hard links once and does not follow links.
    return int(subprocess.check_output([*prefix, 'du', '-sk', '--', str(path)]).split()[0]) * 1024


def main():
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    if sys.argv[1:] == ['space']:
        from base_transfer import next_blob

        stream = sys.stdin.buffer
        request = json.loads(stream.readline(8192))
        size = request['manifest_bytes']
        if type(size) is not int or not 2 <= size <= int(os.environ['AIDASH_NODE_CACHE_BYTES']):
            raise ValueError('invalid Space Base manifest size')
        data = stream.read(size)
        if len(data) != size:
            raise ValueError('truncated Space Base manifest')
    elif sys.argv[1:] != ['sweep']:
        request = json.load(sys.stdin)
    cache = NodeCache(
        os.environ['AIDASH_NODE_CACHE'],
        int(os.environ['AIDASH_NODE_CACHE_BYTES']),
        Path('/var/lib/kubelet/pods'),
    )
    if sys.argv[1:] == ['pin']:
        cache.pin(request)
    elif sys.argv[1:] == ['sweep']:
        with cache.lock():
            cache.reserve(0, set())
    elif sys.argv[1:] == ['unpin']:
        with cache.lock():
            (cache.root / 'pins' / (space_id(request['uid']) + '.json')).unlink(missing_ok=True)
    elif sys.argv[1:] == ['image']:
        cache.image(request['image'], set())
    elif sys.argv[1:] == ['space']:
        cache.space(request['space'], request['version'], data, lambda _: next_blob(stream), set())
    else:
        raise SystemExit('unknown node cache command')


if __name__ == '__main__':
    import errno

    try:
        main()
    except CacheFull:
        sys.exit(75)
    except OSError as error:
        if error.errno in (errno.ENOSPC, errno.EDQUOT):
            sys.exit(75)
        raise
