"""Stream a Task Layer's upper directory to the trusted Runner journal at Stint end."""

from contextlib import contextmanager
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import time
from uuid import UUID


def archive(root, output):
    """PAX keeps file metadata and xattrs; overlay whiteouts are device entries."""
    root = Path(root)

    def attributes(info):
        # Overlay deletion markers are identified by their device number. The
        # sandbox cannot open the 0:0 character device to enumerate attributes.
        if info.ischr() and (info.devmajor, info.devminor) == (0, 0):
            return info
        path = root / info.name
        for name in os.listxattr(path, follow_symlinks=False):
            value = os.getxattr(path, name, follow_symlinks=False)
            info.pax_headers['AIDASH.xattr.' + name] = base64.b64encode(value).decode('ascii')
        return info

    with tarfile.open(
        fileobj=output, mode='w|', format=tarfile.PAX_FORMAT, dereference=False
    ) as tar:
        tar.add(str(root), arcname='.', filter=attributes)


def local_disk(controller, claim):
    profile = controller.config.get('storage_profile', 'auto')
    if profile not in ('auto', 'local', 'network'):
        raise ValueError('invalid Task Layer storage profile')
    if profile != 'auto':
        return profile == 'local'
    pv = controller._get('pv', claim['spec']['volumeName'])
    if not pv or pv['spec']['claimRef']['uid'] != claim['metadata']['uid']:
        raise ValueError('unconfirmed Task Layer volume')
    spec = pv['spec']
    return (
        'hostPath' in spec
        or 'local' in spec
        or spec.get('csi', {}).get('driver') in ('topolvm.io', 'local.csi.openebs.io')
    )


@contextmanager
def archive_command(controller, name, stint):
    from execution_pod import base_command

    backend = controller.backend
    if controller._get('pod', name):
        args = ['exec', name, '-c', 'execution', '--'] + base_command('checkpoint-layer')
        yield backend.prepare_helper_exec(args)
        return

    # Once idle, the Task has only its PVC. A trusted read-only Pod can still
    # export the upper on the PVC's node without recreating an execution writer.
    binding = backend.binding
    manifest = json.dumps(binding, sort_keys=True)
    reader = 'layer-read-' + stint
    claim = controller.config['claim_name']
    config = controller.config
    spec = {
        'apiVersion': 'v1',
        'kind': 'Pod',
        'metadata': {
            'name': reader,
            'labels': {'aidash-sandbox': 'true', 'aidash.run/checkpoint': stint},
            'annotations': {'aidash.run/task-placement': manifest},
        },
        'spec': {
            'runtimeClassName': config['runtime_class'],
            'restartPolicy': 'Never',
            'activeDeadlineSeconds': 1860,
            'automountServiceAccountToken': False,
            'nodeSelector': config.get('node_selector', {}),
            'tolerations': config.get('tolerations', []),
            'volumes': [
                {'name': 'layer', 'persistentVolumeClaim': {'claimName': claim, 'readOnly': True}}
            ],
            'containers': [
                {
                    'name': 'reader',
                    'image': config['helper_image'],
                    'command': ['sleep', '1850'],
                    'env': [{'name': 'AIDASH_CHECKPOINT_PLACEMENT', 'value': manifest}],
                    'resources': {'limits': {'cpu': '250m', 'memory': '128Mi'}},
                    'securityContext': {
                        'runAsUser': 0,
                        'readOnlyRootFilesystem': True,
                        'allowPrivilegeEscalation': False,
                        'capabilities': {'drop': ['ALL'], 'add': ['DAC_READ_SEARCH']},
                    },
                    'volumeMounts': [
                        {'name': 'layer', 'mountPath': '/task-layer', 'readOnly': True}
                    ],
                }
            ],
        },
    }
    old = controller._get('pod', reader)
    if old:
        if old['metadata'].get('labels', {}).get('aidash.run/checkpoint') != stint:
            raise ValueError('checkpoint reader identity differs')
        if old['metadata'].get('annotations', {}).get(
            'aidash.run/task-placement'
        ) != manifest or old.get('status', {}).get('phase') in ('Failed', 'Succeeded'):
            backend.kube(['delete', 'pod', reader, '--wait=true'])
            old = None
    if not old:
        backend.kube(['create', '-f', '-'], json.dumps(spec).encode())
    keep = False
    try:
        backend.kube(
            ['wait', '--for=condition=Ready', 'pod/' + reader, '--timeout=120s'], timeout=125
        )
        key = (binding['pod_id'], binding['pod_generation'])
        deadline = backend.runner.task_pods.deadlines.get(key, 0)
        if deadline <= time.time() + 1:
            from execution_pod import ExecutionPodError

            keep = True
            raise ExecutionPodError('stale_generation', 'renew the checkpoint reader lease')
        yield (
            [
                'exec',
                reader,
                '-c',
                'reader',
                '--',
                'python3',
                '-I',
                '/opt/aidash/layer_checkpoint.py',
                'read-layer',
                manifest,
                str(deadline),
            ],
            b'',
        )
    finally:
        if not keep:
            backend.kube(['delete', 'pod', reader, '--ignore-not-found', '--wait=true'])


def manifest_page(data, offset):
    """Return upper entries and immutable byte ranges in the verified snapshot."""
    if type(offset) is not int or not 0 <= offset <= data.stat().st_size:
        raise ValueError('invalid snapshot offset')
    entries = []
    with data.open('rb') as source:
        source.seek(offset)
        if not source.read(512).strip(b'\0'):
            return {'entries': [], 'next': None}
        source.seek(offset)
        # A page always starts at the first header (including PAX extensions).
        with tarfile.open(fileobj=source, mode='r:') as tar:
            for member in tar:
                path = member.name.removeprefix('./')
                if path == '.':
                    continue
                if not path or any(p in ('', '.', '..') for p in path.split('/')):
                    raise ValueError('invalid layer member path')
                entry = {'path': path}
                if member.isfile():
                    entry.update(kind='file', size=member.size, offset=member.offset_data)
                elif member.ischr() and (member.devmajor, member.devminor) == (0, 0):
                    entry['kind'] = 'deleted'
                elif member.isdir():
                    opaque = any(member.pax_headers.get('AIDASH.xattr.' + prefix + '.overlay.opaque') == 'eQ=='
                                 for prefix in ('trusted', 'user'))
                    entry['kind'] = 'opaque' if opaque else 'directory'
                else:
                    entry['kind'] = 'unsupported'
                entries.append(entry)
                if len(entries) == 512:
                    return {'entries': entries, 'next': tar.offset}
    return {'entries': entries, 'next': None}


def checkpoint(controller, route, request):
    from control import scratch_resource_name
    from runner_journal import save, sync_directory

    stint = str(UUID(request['stint_id']))
    backend = controller.backend
    directory = backend.root.parent / 'checkpoints'
    directory.mkdir(mode=0o700, exist_ok=True)
    data = directory / (stint + '.tar')
    marker = directory / (stint + '.json')
    if route == '/v2/layer/release':
        data.unlink(missing_ok=True)
        marker.unlink(missing_ok=True)
        sync_directory(directory)
        return {'released': True}
    if route == '/v2/layer/manifest':
        return manifest_page(data, request['offset'])
    if route == '/v2/layer/read':
        offset = request['offset']
        if type(offset) is not int or not 0 <= offset <= data.stat().st_size:
            raise ValueError('invalid checkpoint offset')
        limit = request.get('limit', 1 << 20)
        if type(limit) is not int or not 1 <= limit <= 1 << 20:
            raise ValueError('invalid checkpoint chunk size')
        with data.open('rb') as source:
            source.seek(offset)
            return {'data': base64.b64encode(source.read(limit)).decode('ascii')}
    if marker.is_file() and data.is_file():
        return json.loads(marker.read_bytes())
    claim = controller._get('pvc', controller.config['claim_name'])
    if not claim or not claim.get('spec', {}).get('volumeName'):
        raise ValueError('Task Layer volume unavailable')
    if request.get('snapshot') is not True and not local_disk(controller, claim):
        return {'local': False}
    name = scratch_resource_name(request['scratch_space_id'])
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as temp:
        temporary = Path(temp.name)
    try:
        with (
            temporary.open('wb') as out,
            archive_command(controller, name, stint) as (args, bundle),
        ):
            subprocess.run(
                backend.command + args,
                env=backend.environment,
                input=bundle or b'',
                stdout=out,
                timeout=1800,
                check=True,
            )
            out.flush()
            os.fsync(out.fileno())
        with temporary.open('rb') as source:
            checksum = hashlib.file_digest(source, 'sha256').hexdigest()
        result = {'local': True, 'digest': checksum, 'bytes': temporary.stat().st_size}
        os.replace(temporary, data)
        save(marker, result)
        return result
    finally:
        temporary.unlink(missing_ok=True)


if __name__ == '__main__':
    if sys.argv[1:2] == ['read-layer']:
        if json.loads(sys.argv[2]) != json.loads(
            os.environ['AIDASH_CHECKPOINT_PLACEMENT']
        ) or time.time() >= int(sys.argv[3]):
            raise SystemExit('stale checkpoint reader generation')
        archive('/task-layer/upper', sys.stdout.buffer)
    else:
        archive('/scratch-system/upper', sys.stdout.buffer)
