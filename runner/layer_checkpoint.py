"""Stream a Task Layer's upper directory to the trusted Runner journal at Stint end."""

import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
from uuid import UUID


def archive(root, output):
    """PAX keeps file metadata and xattrs; overlay whiteouts are device entries."""
    root = Path(root)

    def attributes(info):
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


def checkpoint(controller, route, request):
    from control import scratch_resource_name
    from execution_pod import base_command
    from runner_journal import save, sync_directory

    stint = str(UUID(request['stint_id']))
    backend = controller.backend
    directory = backend.root / 'checkpoints'
    directory.mkdir(mode=0o700, exist_ok=True)
    data = directory / (stint + '.tar')
    marker = directory / (stint + '.json')
    if route == '/v2/layer/release':
        data.unlink(missing_ok=True)
        marker.unlink(missing_ok=True)
        sync_directory(directory)
        return {'released': True}
    if route == '/v2/layer/read':
        offset = request['offset']
        if type(offset) is not int or not 0 <= offset <= data.stat().st_size:
            raise ValueError('invalid checkpoint offset')
        with data.open('rb') as source:
            source.seek(offset)
            return {'data': base64.b64encode(source.read(1 << 20)).decode('ascii')}
    if marker.is_file() and data.is_file():
        return json.loads(marker.read_bytes())
    claim = controller._get('pvc', controller.config['claim_name'])
    if not claim or not claim.get('spec', {}).get('volumeName'):
        raise ValueError('Task Layer volume unavailable')
    if not local_disk(controller, claim):
        return {'local': False}
    name = scratch_resource_name(request['scratch_space_id'])
    args = ['exec', name, '-c', 'execution', '--'] + base_command('checkpoint-layer')
    args, bundle = backend.prepare_helper_exec(args)
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as temp:
        temporary = Path(temp.name)
    try:
        with temporary.open('wb') as out:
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
    archive('/scratch-system/upper', sys.stdout.buffer)
