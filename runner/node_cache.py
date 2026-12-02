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
import tempfile
import time
from uuid import UUID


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
            yield

    def entries(self):
        for marker in (self.root / 'metadata').glob('*.json'):
            row = json.loads(marker.read_bytes())
            path = self.root / row['path']
            if path.is_dir():
                yield marker, path, row
            else:
                marker.unlink()

    def reserve(self, size, pinned):
        for record in (self.root / 'pins').glob('*.json'):
            # Kubelet removes the Pod directory after tearing down its mounts.
            if self.kubelet_pods and not (self.kubelet_pods / space_id(record.stem)).exists():
                record.unlink()
                continue
            pinned.update(json.loads(record.read_bytes()))
        rows = sorted(self.entries(), key=lambda entry: entry[2]['used_at'])
        total = sum(row['size'] for _, _, row in rows)
        for marker, path, row in rows:
            if size + total <= self.limit:
                break
            if row['path'] in pinned:
                continue
            trash = self.root / '.evicted'
            if trash.exists():
                shutil.rmtree(trash)
            os.rename(path, trash)
            marker.unlink()
            shutil.rmtree(trash)
            total -= row['size']
        if size + total > self.limit:
            raise ValueError('node image and Space Base cache capacity exhausted')

    def install(self, relative, fill, pinned):
        target = self.root / relative
        metadata = self.root / 'metadata'
        metadata.mkdir(exist_ok=True)
        marker = metadata / (hashlib.sha256(relative.encode()).hexdigest() + '.json')
        from runner_journal import save, sync_directory

        with self.lock():
            staging = self.root / '.installing'
            pending = self.root / '.install.json'
            trash = self.root / '.evicted'
            if trash.exists():
                shutil.rmtree(trash)
            if pending.exists():
                # A restart may fall between publishing the directory and indexing it.
                prior = json.loads(pending.read_bytes())
                published = self.root / prior['path']
                if published.exists():
                    prior_marker = metadata / (
                        hashlib.sha256(prior['path'].encode()).hexdigest() + '.json'
                    )
                    save(prior_marker, prior)
                pending.unlink()
            if staging.exists():
                shutil.rmtree(staging)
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
            with tempfile.TemporaryDirectory(dir=self.root) as source:
                # Kubelet authenticated and pulled this pinned image for the environment init.
                # containerd's snapshot paths live in the node mount namespace.
                host = ['/usr/bin/nsenter', '--target', '1', '--mount', '--root', '--wd=/']
                cmd = [*host, ctr, '--namespace', 'k8s.io', 'images']
                subprocess.run([*cmd, 'mount', reference, source], check=True, stdout=sys.stderr)
                try:
                    size = allocated_bytes(Path(source), host)
                    self.reserve(size, pinned)
                    subprocess.run(
                        [*host, 'cp', '-a', '--', source + '/.', str(target)], check=True
                    )
                finally:
                    subprocess.run([*cmd, 'unmount', source], check=True, stdout=sys.stderr)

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
                    while chunk := source.read(1 << 20):
                        consumed += len(chunk)
                        self.reserve(consumed, pinned)
                        out.write(chunk)
                        checksum.update(chunk)
                if checksum.hexdigest() != file_digest:
                    raise ValueError('Space Base file digest mismatch')

        return self.install(f'spaces/{space_id(space)}/{digest(version)}', extract, pinned)


def allocated_bytes(path, prefix=()):
    # du uses allocated blocks, counts hard links once and does not follow links.
    return int(subprocess.check_output([*prefix, 'du', '-sk', '--', str(path)]).split()[0]) * 1024


if __name__ == '__main__':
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
    else:
        request = json.load(sys.stdin)
    cache = NodeCache(
        os.environ['AIDASH_NODE_CACHE'],
        int(os.environ['AIDASH_NODE_CACHE_BYTES']),
        Path('/var/lib/kubelet/pods'),
    )
    if sys.argv[1:] == ['pin']:
        from runner_journal import save

        with cache.lock():
            folder = cache.root / 'pins'
            folder.mkdir(mode=0o700, exist_ok=True)
            if not (cache.kubelet_pods / space_id(request['uid'])).is_dir():
                raise ValueError('Pod cache pin requires a local kubelet Pod directory')
            references = [f'spaces/{space_id(request["space"])}/{digest(request["version"])}']
            if request['source'] == 'nodeCache':
                references.append(
                    'images/' + digest(request['image'].rsplit('@sha256:', 1)[1]) + '/rootfs'
                )
            save(folder / (space_id(request['uid']) + '.json'), references)
    elif sys.argv[1:] == ['unpin']:
        with cache.lock():
            (cache.root / 'pins' / (space_id(request['uid']) + '.json')).unlink(missing_ok=True)
    elif sys.argv[1:] == ['image']:
        cache.image(request['image'], set())
    elif sys.argv[1:] == ['space']:
        cache.space(request['space'], request['version'], data, lambda _: next_blob(stream), set())
    else:
        raise SystemExit('unknown node cache command')
