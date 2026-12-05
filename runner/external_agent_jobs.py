"""Durable launches of the fixed ACP executable in private Runner Pods."""
import hashlib
from ipaddress import ip_address, ip_network
import json
import re
from secrets import token_urlsafe
import subprocess
import threading
import time

from runner_journal import Rejected, identity, save

HARNESS = {'claude_code', 'codex', 'antigravity'}
TERMINAL = {'completed', 'failed', 'cancelled', 'uncertain'}
MAX_REQUEST = 1024 * 1024
MAX_REPLY = 8 * 1024 * 1024
LABEL = 'aidash-external-agent'
SCREEN_LABEL = 'aidash-external-agent-screen'
ADAPTERS = '/opt/aidash/adapters/node_modules/.bin'


def canonical(value):
    return json.dumps(value, separators=(',', ':'), sort_keys=True).encode()


def validate_request(request):
    if not isinstance(request, dict) or request.keys() != {'operation_id', 'profile_id', 'job'}:
        raise Rejected(400, 'invalid External Agent job')
    if not isinstance(request['operation_id'], str):
        raise Rejected(400, 'invalid External Agent operation id')
    operation = identity(request['operation_id'])
    profile = request['profile_id']
    job = request['job']
    if not isinstance(profile, str) or not re.fullmatch('[0-9a-f]{64}', profile):
        raise Rejected(400, 'invalid External Agent profile')
    if not isinstance(job, dict) or job.keys() != {'harness', 'timeout_seconds', 'request'}:
        raise Rejected(400, 'invalid ACP job')
    harness, seconds, call = job['harness'], job['timeout_seconds'], job['request']
    if not isinstance(harness, str) or harness not in HARNESS or type(seconds) is not int or not 1 <= seconds <= 3600:
        raise Rejected(400, 'invalid ACP job settings')
    if not isinstance(call, dict) or not isinstance(call.get('operation'), str):
        raise Rejected(400, 'invalid ACP request')
    fields = {
        'inspect_authentication': {'operation'},
        'authenticate': {'operation'},
        'prompt': {'operation', 'text', 'model', 'session'},
        'recover_history': {'operation', 'session'},
    }.get(call['operation'])
    if fields is None or not call.keys() <= fields:
        raise Rejected(400, 'invalid External Agent operation')
    if (call['operation'] == 'prompt' and not isinstance(call.get('text'), str)
            or call['operation'] == 'recover_history' and not isinstance(call.get('session'), str)
            or any(call.get(field) is not None and not isinstance(call[field], str) for field in ('model', 'session'))):
        raise Rejected(400, 'invalid ACP operation parameters')
    if len(json.dumps(job, separators=(',', ':'), ensure_ascii=False).encode()) > MAX_REQUEST:
        raise Rejected(413, 'ACP job size limit')
    # The trusted server supplies a person identifier. The caller has no say in
    # the claim name or which provider profile a job can mount.
    profile_key = hashlib.sha256(canonical([profile, harness])).hexdigest()
    return operation, profile_key


class ExternalAgentJobs:
    def __init__(self, runner, profile):
        self.runner = runner
        self.root = runner.root / 'external-agent-jobs'
        self.root.mkdir(mode=0o700, exist_ok=True)
        self.image = profile['image']
        self.storage_class = profile['storage_class']
        self.screen_port = profile.get('handover_port')
        if self.screen_port is not None and (type(self.screen_port) is not int or not 1024 <= self.screen_port <= 65535):
            raise ValueError('invalid External Agent handover port')
        if not re.fullmatch(r'[^\s]+@sha256:[0-9a-f]{64}', self.image) or not self.storage_class:
            raise ValueError('External Agent image must be digest pinned and have a CSI storage class')
        address = ip_address(profile['proxy_ip'])
        port = profile['proxy_port']
        if (type(port) is not int or not 1 <= port <= 65535 or address.is_loopback
                or address.is_unspecified or address.is_multicast or address.is_link_local):
            raise ValueError('invalid External Agent proxy address')
        self.proxy = f'http://{address if address.version == 4 else f"[{address}]"}:{port}'
        self.lock = threading.RLock()
        self.active = set()
        self.pending = set()
        self.last_completed = 0
        policy = {
            'apiVersion': 'networking.k8s.io/v1', 'kind': 'NetworkPolicy',
            'metadata': {'name': 'aidash-external-agent-egress'},
            'spec': {
                'podSelector': {'matchLabels': {LABEL: 'true'}},
                'policyTypes': ['Ingress', 'Egress'], 'ingress': [],
                'egress': [{'to': [{'ipBlock': {'cidr': str(ip_network(address))}}],
                            'ports': [{'protocol': 'TCP', 'port': port}]}],
            },
        }
        runner.kube(['apply', '-f', '-'], canonical(policy))
        for path in self.root.glob('*.json'):
            record = self.read(path.stem)
            if record['status'] not in TERMINAL:
                self.pending.add(path.stem)
                self.start(path.stem)
            elif record.get('finished_at'):
                self.last_completed = max(self.last_completed, record['finished_at'])

    def read(self, operation):
        try:
            return json.loads((self.root / (operation + '.json')).read_bytes())
        except FileNotFoundError:
            raise Rejected(404, 'External Agent job unavailable') from None

    def write(self, record):
        save(self.root / (record['operation_id'] + '.json'), record)

    @staticmethod
    def public(record):
        return {key: record[key] for key in ('operation_id', 'status', 'reply', 'error') if key in record}

    def accept(self, request):
        operation, profile = validate_request(request)
        digest = hashlib.sha256(canonical(request)).hexdigest()
        authenticate = request['job']['request']['operation'] == 'authenticate'
        if authenticate and self.screen_port is None:
            raise Rejected(409, 'External Agent handover unavailable')
        with self.lock:
            if (self.root / (operation + '.json')).exists():
                record = self.read(operation)
                if record['digest'] is not None and record['digest'] != digest:
                    raise Rejected(409, 'External Agent job already names a different request')
                if record['status'] not in TERMINAL:
                    self.start(operation)
                return self.public(record)
            if not self.runner.proven:
                raise Rejected(503, 'Runner isolation is not proven')
            record = {'operation_id': operation, 'profile': profile, 'digest': digest, 'status': 'accepted',
                      'job': request['job'], 'image': self.image, 'cancel': False}
            if authenticate:
                record.update(screen_token=token_urlsafe(32), screen_port=self.screen_port)
            self.write(record)
            self.pending.add(operation)
            self.start(operation)
            return self.public(record)

    def status(self, operation):
        with self.lock:
            return self.public(self.read(identity(operation)))

    def screen(self, operation):
        operation = identity(operation)
        with self.lock:
            record = self.read(operation)
            if record['status'] != 'dispatching' or record['cancel'] or 'screen_token' not in record:
                raise Rejected(404, 'External Agent handover screen unavailable')
        name = self.pod_name(operation)
        result = self.runner.kube(['get', 'pod', name, '--ignore-not-found', '-o', 'json'], timeout=5, check=False)
        if result.returncode or not result.stdout.strip():
            raise Rejected(404, 'External Agent handover screen unavailable')
        pod = json.loads(result.stdout)
        metadata = pod.get('metadata', {})
        raw_ip = pod.get('status', {}).get('podIP')
        if (metadata.get('annotations', {}).get('aidash/digest') != record['digest']
                or metadata.get('labels', {}).get(SCREEN_LABEL) != 'true' or not raw_ip):
            raise Rejected(404, 'External Agent handover screen unavailable')
        marker = self.runner.kube(['exec', name, '-c', 'acp', '--', '/usr/bin/test', '-f',
                                   '/tmp/acp-handover-ready'], timeout=5, check=False)
        if marker.returncode:
            raise Rejected(404, 'External Agent handover screen unavailable')
        with self.lock:
            current = self.read(operation)
            if current['status'] != 'dispatching' or current['cancel']:
                raise Rejected(404, 'External Agent handover screen unavailable')
        return {'address': str(ip_address(raw_ip)), 'port': record['screen_port'], 'token': record['screen_token']}

    def cancel(self, operation):
        with self.lock:
            operation = identity(operation)
            if not (self.root / (operation + '.json')).exists():
                # Fence a delayed submission before reporting that it never ran.
                record = {'operation_id': operation, 'digest': None, 'status': 'cancelled',
                          'cancel': True, 'finished_at': time.time()}
                self.write(record)
                return self.public(record)
            record = self.read(operation)
            if record['status'] not in TERMINAL:
                already_cancelled = record['cancel']
                record['cancel'] = True
                self.write(record)
                if record['status'] == 'dispatching' and not already_cancelled:
                    threading.Thread(target=self.stop_dispatched, args=(record,), daemon=True).start()
            return self.public(record)

    def stop_dispatched(self, record):
        try:
            self.retire(record)
        except (KeyError, RuntimeError, ValueError, OSError, subprocess.SubprocessError):
            # Execution still has its job deadline and its own retirement path.
            pass

    def acknowledge(self, operation):
        with self.lock:
            record = self.read(identity(operation))
            if record['status'] not in TERMINAL:
                raise Rejected(409, 'External Agent job is still active')
            record.pop('reply', None)
            self.write(record)
            return {'acknowledged': True}

    def activity(self):
        with self.lock:
            return len(self.pending), self.last_completed

    @staticmethod
    def pod_name(operation):
        return 'acp-job-' + operation

    @staticmethod
    def claim_name(profile):
        return 'acp-profile-' + profile[:48]

    def manifest(self, record):
        name = self.pod_name(record['operation_id'])
        claim = self.claim_name(record['profile'])
        deadline = record['job']['timeout_seconds'] + 180
        mounts = {'profile': '/profile', 'work': '/work', 'temp': '/tmp'}
        labels = {'aidash-sandbox': 'true', LABEL: 'true'}
        if 'screen_token' in record:
            labels[SCREEN_LABEL] = 'true'
        return {
            'apiVersion': 'v1', 'kind': 'Pod',
            'metadata': {'name': name, 'labels': labels,
                         'annotations': {'aidash/digest': record['digest']}},
            'spec': {
                'runtimeClassName': self.runner.config['runtime_class'], 'restartPolicy': 'Never',
                'activeDeadlineSeconds': deadline, 'terminationGracePeriodSeconds': 5,
                'automountServiceAccountToken': False, 'enableServiceLinks': False,
                'shareProcessNamespace': False, 'hostNetwork': False, 'hostPID': False, 'hostIPC': False,
                'dnsPolicy': 'None', 'dnsConfig': {'nameservers': ['127.0.0.1']},
                'nodeSelector': self.runner.config.get('node_selector', {}),
                'tolerations': self.runner.config.get('tolerations', []),
                'securityContext': {'fsGroup': 10000, 'fsGroupChangePolicy': 'OnRootMismatch'},
                'containers': [{
                    'name': 'acp', 'image': record['image'], 'imagePullPolicy': 'IfNotPresent',
                    # The controller execs the fixed binary only after journaling dispatch.
                    'command': ['/bin/sleep', str(deadline)],
                    'env': [{'name': 'AIDASH_ACP_HTTPS_PROXY', 'value': self.proxy}],
                    'securityContext': {'runAsNonRoot': True, 'runAsUser': 10000, 'runAsGroup': 10000,
                                        'allowPrivilegeEscalation': False, 'readOnlyRootFilesystem': True,
                                        'capabilities': {'drop': ['ALL']}, 'seccompProfile': {'type': 'RuntimeDefault'}},
                    'resources': {'requests': {'cpu': '250m', 'memory': '256Mi'},
                                  'limits': {'cpu': '2', 'memory': '2Gi', 'ephemeral-storage': '2Gi'}},
                    'volumeMounts': [{'name': volume, 'mountPath': path} for volume, path in mounts.items()],
                }],
                'volumes': [{'name': 'profile', 'persistentVolumeClaim': {'claimName': claim}},
                            {'name': 'work', 'emptyDir': {'sizeLimit': '1Gi'}},
                            {'name': 'temp', 'emptyDir': {'sizeLimit': '256Mi'}}],
            },
        }

    def ensure_profile(self, key):
        name = self.claim_name(key)
        spec = {'accessModes': ['ReadWriteOncePod'], 'storageClassName': self.storage_class,
                'resources': {'requests': {'storage': '1Gi'}}}
        manifest = {'apiVersion': 'v1', 'kind': 'PersistentVolumeClaim',
                    'metadata': {'name': name, 'labels': {LABEL: 'true'},
                                 'annotations': {'aidash/profile': key}}, 'spec': spec}
        # create may race another job of the same person. Compare observed
        # ownership and access mode before accepting either creation result.
        self.runner.kube(['create', '-f', '-'], canonical(manifest), check=False)
        observed = self.runner.kube_json(['get', 'persistentvolumeclaim', name, '-o', 'json'])
        if (observed['metadata'].get('annotations', {}).get('aidash/profile') != key
                or observed['spec'].get('accessModes') != spec['accessModes']
                or observed['spec'].get('storageClassName') != self.storage_class):
            raise RuntimeError('External Agent profile identity mismatch')

    def start(self, operation):
        if operation not in self.active:
            self.active.add(operation)
            threading.Thread(target=self.run, args=(operation,), daemon=True).start()

    def dispatch(self, record):
        operation = record['operation_id']
        name = self.pod_name(operation)
        self.ensure_profile(record['profile'])
        self.runner.kube(['create', '-f', '-'], canonical(self.manifest(record)))
        self.runner.kube(['wait', '--for=condition=Ready', 'pod/' + name, '--timeout=150s'], timeout=160)
        pod = self.runner.kube_json(['get', 'pod', name, '-o', 'json'])
        if pod['metadata'].get('annotations', {}).get('aidash/digest') != record['digest']:
            raise RuntimeError('External Agent Pod identity mismatch')
        with self.lock:
            record = self.read(operation)
            if record['cancel']:
                return {'status': 'cancelled'}
            record['status'] = 'dispatching'
            self.write(record)
        command = ['exec', '-i', name, '-c', 'acp', '--']
        job = record['job']
        request = job
        if 'screen_token' in record:
            command += ['/usr/bin/python3', '/opt/aidash/account_handover.py']
            request = {'job': job, 'screen_token': record['screen_token'], 'screen_port': record['screen_port']}
        else:
            command += ['/usr/local/bin/aidash-acp', ADAPTERS, '/profile', '/work']
        result = self.runner.kube(command, canonical(request), timeout=job['timeout_seconds'] + 15, check=False)
        if result.returncode or len(result.stdout) > MAX_REPLY:
            return {'status': 'uncertain', 'error': 'ACP worker exit or reply could not be confirmed'}
        reply = json.loads(result.stdout)
        if not isinstance(reply, dict) or not isinstance(reply.get('status'), str):
            raise ValueError('invalid ACP worker reply')
        return {'status': 'completed', 'reply': reply}

    def retire(self, record):
        name = self.pod_name(record['operation_id'])
        current = self.runner.kube(['get', 'pod', name, '--ignore-not-found', '-o', 'json'], check=False)
        if current.returncode:
            return False
        if not current.stdout.strip():
            return True
        pod = json.loads(current.stdout)
        if pod['metadata'].get('annotations', {}).get('aidash/digest') != record['digest']:
            return False
        deleted = self.runner.kube(['delete', 'pod', name, '--ignore-not-found', '--wait=true', '--timeout=20s'],
                                   timeout=25, check=False)
        return not deleted.returncode

    def run(self, operation):
        try:
            with self.lock:
                record = self.read(operation)
                previous = record['status']
                if previous == 'accepted' and not record['cancel'] and self.runner.proven:
                    record['status'] = 'starting'
                    self.write(record)
            if previous != 'accepted':
                # Only the dispatching state may have sent a prompt. Observe
                # and retire a previously created Pod without rerunning it.
                status = 'failed' if previous == 'starting' else 'uncertain'
                outcome = record.get('outcome', {'status': status, 'error': 'ACP job interrupted before settlement'})
            elif record['cancel']:
                outcome = {'status': 'cancelled'}
            elif record['status'] == 'starting':
                try:
                    outcome = self.dispatch(record)
                except (KeyError, RuntimeError, ValueError, OSError, subprocess.SubprocessError):
                    dispatched = self.read(operation)['status'] == 'dispatching'
                    outcome = {'status': 'uncertain' if dispatched else 'failed',
                               'error': 'ACP dispatch interrupted' if dispatched else 'ACP sandbox unavailable'}
            else:
                outcome = {'status': 'failed', 'error': 'Runner isolation is not proven'}
            with self.lock:
                record = self.read(operation)
                record.update(status='retiring', outcome=outcome)
                self.write(record)
            # A failed deletion stays busy. The Pod deadline also stops the
            # sandbox when the controller is down before retirement succeeds.
            while True:
                try:
                    if self.retire(record):
                        break
                except (KeyError, RuntimeError, ValueError, OSError, subprocess.SubprocessError):
                    pass
                time.sleep(5)
            with self.lock:
                record = self.read(operation)
                record.update(outcome, finished_at=time.time())
                record.pop('job', None)
                record.pop('screen_token', None)
                record.pop('outcome', None)
                self.write(record)
                self.pending.discard(operation)
                self.last_completed = max(self.last_completed, record['finished_at'])
        finally:
            with self.lock:
                self.active.discard(operation)
