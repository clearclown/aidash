"""Transfer immutable Space Base blobs to the guard of the scheduled node."""

import base64
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
import shutil
import subprocess
import threading

from node_cache import digest, manifest_files
from runner_journal import sync_directory


@contextmanager
def active_transfer(folder):
    while True:
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        try:
            fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
        except FileNotFoundError:
            continue
        try:
            fcntl.flock(fd, fcntl.LOCK_SH)
            # An expiration may have removed this directory while we waited.
            if os.fstat(fd).st_nlink == 0:
                continue
            os.utime(fd)
            yield
            return
        finally:
            os.close(fd)


def expire_transfers(root, older_than):
    for folder in root.glob('*/*'):
        try:
            fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY)
        except FileNotFoundError:
            continue
        try:
            try:
                fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                continue
            if os.fstat(fd).st_mtime < older_than:
                shutil.rmtree(folder)
        finally:
            os.close(fd)


def receive(folder, route, request):
    with active_transfer(folder):
        return receive_chunk(folder, route, request)


def receive_chunk(folder, route, request):
    """A retry may restart a transfer or repeat the last accepted chunk."""
    checksum = digest(request['digest'])
    target = folder / checksum
    if route == '/v2/base/has':
        return target.is_file()
    with target.with_suffix('.lock').open('ab') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        return append_chunk(folder, target, checksum, request)


def append_chunk(folder, target, checksum, request):
    if target.is_file():
        return target.is_file()
    offset = request['offset']
    data = base64.b64decode(request['data'], validate=True)
    if type(offset) is not int or offset < 0 or len(data) > 1 << 20:
        raise ValueError('invalid Space Base chunk')
    partial = target.with_suffix('.partial')
    with partial.open('a+b') as out:
        size = out.tell()
        if offset > size:
            raise ValueError('missing Space Base chunk')
        overlap = min(len(data), size - offset)
        out.seek(offset)
        if out.read(overlap) != data[:overlap]:
            raise ValueError('conflicting Space Base chunk')
        out.write(data[overlap:])
        if request['complete'] is True:
            if data or size != offset:
                raise ValueError('invalid final Space Base chunk')
            out.seek(0)
            sha = hashlib.sha256()
            while chunk := out.read(1 << 20):
                sha.update(chunk)
            if sha.hexdigest() != checksum:
                partial.unlink()
                raise ValueError('staged blob digest mismatch')
            os.fsync(out.fileno())
            os.replace(partial, target)
            sync_directory(folder)
    return True


def materialize(backend, guard, request, folder):
    with active_transfer(folder):
        send_version(backend, guard, request, folder)


def send_version(backend, guard, request, folder):
    version = request['version']
    manifest = (folder / version).read_bytes()
    files = manifest_files(manifest, version)
    header = dict(request, manifest_bytes=len(manifest))
    command = backend.command + guard + ['space']
    with subprocess.Popen(command, stdin=subprocess.PIPE, env=backend.environment) as process:
        timer = threading.Timer(1800, process.kill)
        timer.start()
        try:
            try:
                with process.stdin as stream:
                    stream.write(json.dumps(header).encode() + b'\n')
                    stream.write(manifest)
                    for checksum in files.values():
                        with (folder / checksum).open('rb') as source:
                            stream.write(os.fstat(source.fileno()).st_size.to_bytes(8, 'big'))
                            shutil.copyfileobj(source, stream, 1 << 20)
            except BrokenPipeError:
                # A guard that already has this version returns without reading the body.
                pass
            if process.wait():
                raise RuntimeError('node guard could not materialize the Space Base')
        finally:
            timer.cancel()


@contextmanager
def next_blob(stream):
    size = stream.read(8)
    if len(size) != 8:
        raise ValueError('missing Space Base file length')

    class BoundedReader:
        remaining = int.from_bytes(size, 'big')

        def read(self, count):
            chunk = stream.read(min(count, self.remaining))
            if self.remaining and not chunk:
                raise ValueError('incomplete Space Base file')
            self.remaining -= len(chunk)
            return chunk

    yield BoundedReader()
