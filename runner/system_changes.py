"""Allocation-local inotify observer. Only supervisors outside the guest root use the socket."""
import ctypes
import errno
import json
import os
from pathlib import Path
import select
import socket
import struct
import threading
import time


CREATE = 0x100 | 0x80  # IN_CREATE, IN_MOVED_TO
REMOVE = 0x200 | 0x40  # IN_DELETE, IN_MOVED_FROM
CHANGE = 0x4 | 0x8  # IN_ATTRIB, IN_CLOSE_WRITE
DIRECTORY = 0x40000000
OVERFLOW = 0x4000
IGNORED = 0x8000
EXCLUDED = {'scratch', 'work', 'proc', 'sys', 'dev', 'tmp', '.aidash-helpers', 'var/lib/docker'}
CHANGE_LOG_BYTES = 64 * 1024 * 1024
CHANGE_LOG_FILES = 3
GAP_SECONDS = 60
_last_gap = {}


class WatchOverflow(Exception):
    pass


def rotate(path):
    """Keep the current changes log and three rotated files."""
    try:
        if path.stat().st_size < CHANGE_LOG_BYTES:
            return
    except FileNotFoundError:
        return
    for index in range(CHANGE_LOG_FILES - 1, 0, -1):
        older = path.with_name(f'{path.name}.{index}')
        if older.exists():
            os.replace(older, path.with_name(f'{path.name}.{index + 1}'))
    os.replace(path, path.with_name(f'{path.name}.1'))


def log(state, **fields):
    now = time.time()
    if 'gap' in fields:
        # A broken observer would otherwise write the same gap every second.
        key = (str(state), str(fields['gap']))
        if now - _last_gap.get(key, 0.0) < GAP_SECONDS:
            return
        _last_gap[key] = now
    record = dict(recorded_at=now, pod_uid=os.environ.get('AIDASH_POD_UID'), **fields)
    def append():
        rotate(state / 'changes.jsonl')
        fd = os.open(state / 'changes.jsonl', os.O_WRONLY | os.O_APPEND | os.O_CREAT | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, 'a') as file:
            file.write(json.dumps(record, separators=(',', ':')) + '\n')
    try:
        append()
    except OSError as error:
        if error.errno in (errno.ENOSPC, errno.EDQUOT):
            try:
                (state / '.space-reserve').unlink()
                append()
                return
            except OSError as retry:
                error = retry
        try:
            os.write(2, f'System Change log unavailable: {error}\n'.encode())
        except OSError:
            pass


def register(state, operation, run):
    client = None
    try:
        client = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        # A rescan of a large tree may run before the observer reads this socket;
        # the registration itself is cheap, so allow for one bounded walk.
        client.settimeout(5)
        client.connect(str(state / 'change-observer.sock'))
        client.sendall(json.dumps([operation, run]).encode())
        if client.recv(1) != b'+':
            raise OSError('observer registration lost')
        return client
    except OSError as error:
        if client is not None:
            client.close()
        log(state, gap=str(error), operation_id=operation)
        return None


class Tree:
    def __init__(self, root):
        self.root = root
        self.libc = ctypes.CDLL(None, use_errno=True)
        self.directories = {}
        self.fd = self.libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        if self.fd < 0:
            raise OSError(ctypes.get_errno(), 'inotify_init1')
        try:
            self.scan('', None)
        except BaseException:
            os.close(self.fd)
            raise

    def scan(self, relative, added):
        # Open each component relative to a pinned directory. A concurrent rename
        # or symlink replacement cannot redirect a privileged walk outside root.
        flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
        fd = os.open(self.root, flags)
        try:
            for part in Path(relative).parts:
                child = os.open(part, flags, dir_fd=fd)
                os.close(fd)
                fd = child
            self.watch(fd, relative, added)
        except OSError as error:
            if error.errno not in (errno.ENOENT, errno.ENOTDIR, errno.ELOOP):
                raise
        finally:
            os.close(fd)

    def watch(self, fd, relative, added):
        wd = self.libc.inotify_add_watch(self.fd, f'/proc/self/fd/{fd}'.encode(), CREATE | REMOVE | CHANGE)
        if wd < 0:
            raise OSError(ctypes.get_errno(), 'inotify_add_watch')
        self.directories[wd] = relative
        with os.scandir(fd) as entries:
            for entry in entries:
                path = os.path.join(relative, entry.name)
                if path in EXCLUDED:
                    continue
                if added is not None:
                    added.add(path)
                if entry.is_dir(follow_symlinks=False):
                    try:
                        child = os.open(entry.name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
                    except OSError as error:
                        if error.errno in (errno.ENOENT, errno.ENOTDIR, errno.ELOOP):
                            continue
                        raise
                    try:
                        self.watch(child, path, added)
                    finally:
                        os.close(child)

    def drain(self, state, active):
        # A bounded pass keeps registrations and usage samples responsive while a
        # large change burst is still buffered; the descriptor stays readable.
        for _ in range(32):
            try:
                data = os.read(self.fd, 65536)
            except BlockingIOError:
                return
            changes = {key: set() for key in ('added', 'modified', 'removed')}
            offset = 0
            while offset < len(data):
                wd, mask, _, size = struct.unpack_from('iIII', data, offset)
                name = os.fsdecode(data[offset+16:offset+16+size].split(b'\0', 1)[0])
                offset += 16 + size
                if mask & OVERFLOW:
                    raise WatchOverflow()
                if mask & IGNORED:
                    self.directories.pop(wd, None)
                    continue
                if wd not in self.directories or not name:
                    continue
                path = os.path.join(self.directories[wd], name)
                if path in EXCLUDED:
                    continue
                key = 'added' if mask & CREATE else 'removed' if mask & REMOVE else 'modified'
                changes[key].add(path)
                if mask & DIRECTORY and mask & CREATE:
                    self.scan(path, changes['added'])
                if mask & DIRECTORY and mask & REMOVE:
                    for descendant, directory in list(self.directories.items()):
                        if directory == path or directory.startswith(path + '/'):
                            del self.directories[descendant]
            if any(changes.values()):
                runs = sorted({run for _, run in active.values()})
                ownership = dict(run_id=runs[0]) if len(runs) == 1 else dict(
                    attribution='ambiguous' if runs else 'unobserved', run_ids=runs)
                log(state, changes={k: sorted(v) for k, v in changes.items()},
                    operation_ids=sorted(op for op, _ in active.values()), **ownership)


def publish_usage(state):
    memory = dict(line.split(':', 1) for line in Path('/proc/meminfo').read_text().splitlines())
    threads = 0
    for status in Path('/proc').glob('[0-9]*/status'):
        try:
            threads += next(int(line.split()[1]) for line in status.read_text(errors='replace').splitlines() if line.startswith('Threads:'))
        except (FileNotFoundError, ProcessLookupError):
            continue
    total, available = (int(memory[k].split()[0])*1024 for k in ('MemTotal', 'MemAvailable'))
    import resource
    process_limit = resource.getrlimit(resource.RLIMIT_NPROC)[0]
    temp = state / 'pod-usage.new'
    temp.write_text(json.dumps(dict(memory_bytes=total-available, memory_limit=total, threads=threads, process_limit=process_limit,
                                    sampled_at=time.time(), pod_uid=os.environ['AIDASH_POD_UID'])))
    os.replace(temp, state / 'pod-usage.json')


def publish_usage_forever(state):
    while True:
        try:
            publish_usage(state)
        except (OSError, KeyError, ValueError, StopIteration) as error:
            log(state, gap=f'Pod usage sample unavailable: {error}')
        time.sleep(1)


def observe(root, state):
    path = state / 'change-observer.sock'
    path.unlink(missing_ok=True)
    active = {}
    clients = set()
    # Publish before the baseline walk so admission never rejects a command for a
    # sample older than 3 s while a large tree is being scanned.
    try:
        publish_usage(state)
    except (OSError, KeyError, ValueError, StopIteration) as error:
        log(state, gap=f'Pod usage sample unavailable: {error}')
    threading.Thread(target=publish_usage_forever, args=(state,), name='pod-usage', daemon=True).start()
    tree = Tree(root)

    def drain():
        nonlocal tree
        try:
            tree.drain(state, active)
        except WatchOverflow:
            log(state, gap='inotify overflow', operation_ids=sorted(op for op, _ in active.values()))
            replacement = Tree(root)
            os.close(tree.fd)
            tree = replacement

    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET) as listener:
            listener.bind(str(path))
            os.chmod(path, 0o600)
            listener.listen(128)
            while True:
                ready, _, _ = select.select([listener, tree.fd, *clients], [], [], 1)
                drain()
                for peer in ready:
                    if peer is listener:
                        client, _ = listener.accept()
                        clients.add(client)
                    elif peer in clients:
                        try:
                            packet = peer.recv(4096)
                            if packet and peer not in active:
                                active[peer] = json.loads(packet)
                                peer.send(b'+')
                                continue
                        except OSError:
                            pass
                        drain()
                        active.pop(peer, None)
                        clients.remove(peer)
                        peer.close()
    finally:
        os.close(tree.fd)
        for client in clients:
            client.close()


def serve():
    state = Path('/scratch-system')
    delay = 1
    while True:
        try:
            observe(state / 'image-root/rootfs', state)
            delay = 1
        except Exception as error:
            log(state, gap=str(error))
            time.sleep(delay)
            delay = min(delay * 2, 60)
