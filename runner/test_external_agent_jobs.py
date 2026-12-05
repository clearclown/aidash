"""Exercise the authenticated Runner endpoint and its Kubernetes boundary."""
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Event, Thread
from types import SimpleNamespace
from uuid import uuid4
import json
import time

import pytest

from control import Handler
from external_agent_jobs import ExternalAgentJobs
from runner_journal import save

PROFILE = {'image': 'worker.test/acp@sha256:' + 'a' * 64, 'storage_class': 'csi-rwop',
           'proxy_ip': '192.0.2.20', 'proxy_port': 3128}


class Kubernetes:
    token = 't' * 32
    proven = True
    config = {'runtime_class': 'runsc'}

    def __init__(self, root):
        self.root = root
        self.pods = {}
        self.claims = {}
        self.policies = []
        self.executions = []
        self.running = Event()
        self.stopped = Event()
        self.pause = False
        self.screen_ready = False

    def kube(self, args, data=None, timeout=45, check=True):
        reply = b''
        if args[0] == 'apply':
            self.policies.append(json.loads(data))
        elif args[0] == 'create':
            manifest = json.loads(data)
            name = manifest['metadata']['name']
            if manifest['kind'] == 'Pod':
                assert name not in self.pods
                self.pods[name] = {**manifest, 'status': {'podIP': '10.10.10.10'}}
            else:
                self.claims.setdefault(name, manifest)
        elif args[0] == 'get':
            source = self.pods if args[1] == 'pod' else self.claims
            found = source.get(args[2])
            reply = json.dumps(found).encode() if found else b''
        elif args[0] == 'delete':
            self.pods.pop(args[2], None)
            self.stopped.set()
        elif args[0] == 'exec':
            if args[1] != '-i':
                assert args[1] in self.pods and args[-3:] == ['/usr/bin/test', '-f', '/tmp/acp-handover-ready']
                return SimpleNamespace(returncode=0 if self.screen_ready else 1, stdout=b'', stderr=b'')
            assert args[2] in self.pods
            self.executions.append((args, json.loads(data)))
            self.running.set()
            if self.pause:
                self.stopped.wait(2)
                return SimpleNamespace(returncode=1, stdout=b'', stderr=b'')
            reply = json.dumps({'status': 'stopped', 'reason': 'end_turn', 'records': []}).encode()
        else:
            assert args[0] == 'wait'
        return SimpleNamespace(returncode=0, stdout=reply, stderr=b'')

    def kube_json(self, args):
        return json.loads(self.kube(args).stdout)


def job(operation=None, profile='b' * 64, harness='codex'):
    return {'operation_id': operation or str(uuid4()), 'profile_id': profile,
            'job': {'harness': harness, 'timeout_seconds': 5,
                    'request': {'operation': 'prompt', 'text': 'Create an editable slide deck'}}}


def terminal(read):
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        result = read()
        if result['status'] in ('completed', 'uncertain', 'failed', 'cancelled'):
            return result
        time.sleep(.01)
    pytest.fail('the External Agent job did not settle')


@pytest.fixture
def runner_endpoint(tmp_path):
    kube = Kubernetes(tmp_path)
    kube.external_agent_jobs = ExternalAgentJobs(kube, PROFILE)
    with ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
        server.runner = kube
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def request(method, path, body=None, authorized=True):
            headers = {'Authorization': 'Bearer ' + kube.token} if authorized else {}
            if body is not None:
                headers['Content-Type'] = 'application/json'
            conn = HTTPConnection('127.0.0.1', server.server_port, timeout=4)
            try:
                conn.request(method, '/v3/external-agent-jobs' + path,
                             None if body is None else json.dumps(body), headers)
                response = conn.getresponse()
                return response.status, json.loads(response.read())
            finally:
                conn.close()

        try:
            yield kube, request
        finally:
            server.shutdown()
            thread.join(timeout=3)


def test_runner_admits_one_fixed_launch_and_links_only_its_profile(runner_endpoint):
    kube, request = runner_endpoint
    item = job()
    path = '/' + item['operation_id']
    status, _ = request('POST', '', item, authorized=False)
    assert status == 401
    assert request('GET', '') == (200, {'protocol': 'aidash-external-agent-jobs/1', 'verified': True})
    assert request('POST', '', item)[0] == 200
    settled = terminal(lambda: request('GET', path)[1])
    assert settled['reply'] == {'status': 'stopped', 'reason': 'end_turn', 'records': []}
    assert request('POST', '', item)[1] == settled
    item['job']['request']['text'] = 'Different work'
    assert request('POST', '', item)[0] == 409
    [(argv, delivered)] = kube.executions
    assert argv[-4:] == ['/usr/local/bin/aidash-acp', '/opt/aidash/adapters/node_modules/.bin', '/profile', '/work']
    assert delivered['request']['text'] == 'Create an editable slide deck'
    [(name, claim)] = kube.claims.items()
    assert claim['spec']['accessModes'] == ['ReadWriteOncePod']
    record = kube.external_agent_jobs.read(item['operation_id'])
    manifest = kube.external_agent_jobs.manifest({**record, 'job': item['job']})
    pod = manifest['spec']
    assert not pod['automountServiceAccountToken'] and not pod['hostNetwork']
    assert pod['runtimeClassName'] == 'runsc'
    assert pod['volumes'][0]['persistentVolumeClaim']['claimName'] == name
    assert all('persistentVolumeClaim' not in volume for volume in pod['volumes'][1:])
    assert kube.policies[0]['spec']['egress'] == [{'to': [{'ipBlock': {'cidr': '192.0.2.20/32'}}],
                                                    'ports': [{'protocol': 'TCP', 'port': 3128}]}]
    assert request('POST', path + '/ack')[1] == {'acknowledged': True}
    assert 'reply' not in request('GET', path)[1]
    assert not kube.pods


def test_profile_keys_change_for_another_person_or_harness(runner_endpoint):
    kube, request = runner_endpoint
    requests = [job(), job(profile='c' * 64), job(harness='antigravity')]
    for item in requests:
        assert request('POST', '', item)[0] == 200
        path = '/' + item['operation_id']
        assert terminal(lambda path=path: request('GET', path)[1])['status'] == 'completed'
    assert len(kube.claims) == len(requests)
    invalid = job()
    invalid['job']['request']['argv'] = ['/bin/sh']
    assert request('POST', '', invalid)[0] == 400
    assert len(kube.executions) == len(requests)


def test_cancel_after_dispatch_retires_the_pod_before_reporting_unknown_outcome(runner_endpoint):
    kube, request = runner_endpoint
    kube.pause = True
    item = job()
    assert request('POST', '', item)[0] == 200
    assert kube.running.wait(2)
    path = '/' + item['operation_id']
    assert request('POST', path + '/cancel')[0] == 200
    result = terminal(lambda: request('GET', path)[1])
    assert result['status'] == 'uncertain'
    assert kube.stopped.is_set() and not kube.pods
    assert len(kube.executions) == 1


def test_restart_retires_dispatched_pod_without_delivering_again(tmp_path: Path):
    kube = Kubernetes(tmp_path)
    item = job()
    operation = item['operation_id']
    directory = tmp_path / 'external-agent-jobs'
    directory.mkdir()
    save(directory / (operation + '.json'), {'job': item['job'], 'operation_id': operation,
                                             'profile': 'c' * 64, 'digest': 'old-digest',
                                             'status': 'dispatching', 'cancel': False})
    name = 'acp-job-' + operation
    kube.pods[name] = {'metadata': {'annotations': {'aidash/digest': 'old-digest'}}}
    jobs = ExternalAgentJobs(kube, PROFILE)
    result = terminal(lambda: jobs.status(operation))
    assert result['status'] == 'uncertain'
    assert not kube.executions and not kube.pods
    assert 'job' not in jobs.read(operation)


def test_stop_before_delivery_fences_a_delayed_dispatch(runner_endpoint):
    kube, request = runner_endpoint
    item = job()
    path = '/' + item['operation_id']
    assert request('POST', path + '/cancel')[1]['status'] == 'cancelled'
    assert request('POST', '', item)[1]['status'] == 'cancelled'
    assert not kube.claims and not kube.executions



def test_authentication_screen_requires_a_live_sign_in_job_and_token(runner_endpoint):
    kube, request = runner_endpoint
    kube.pause = True
    item = job()
    item['job']['request'] = {'operation': 'authenticate'}
    path = '/' + item['operation_id']
    assert request('POST', '', item)[0] == 409
    kube.external_agent_jobs.screen_port = 6080
    assert request('GET', '')[1]['handover'] is True
    assert request('POST', '', item)[0] == 200
    assert kube.running.wait(2)
    assert request('GET', path + '/screen', authorized=False)[0] == 401
    assert request('GET', path + '/screen')[0] == 404
    kube.screen_ready = True
    status, screen = request('GET', path + '/screen')
    assert status == 200 and screen['address'] == '10.10.10.10' and screen['port'] == 6080
    assert 'token' not in request('GET', path)[1]
    [(argv, delivered)] = kube.executions
    assert argv[-2:] == ['/usr/bin/python3', '/opt/aidash/account_handover.py']
    assert delivered['job']['request'] == {'operation': 'authenticate'}
    assert delivered['screen_token'] == screen['token'] and len(screen['token']) == 43
    assert next(iter(kube.pods.values()))['metadata']['labels']['aidash-external-agent-screen'] == 'true'
    assert request('POST', path + '/cancel')[0] == 200
    terminal(lambda: request('GET', path)[1])
    assert request('GET', path + '/screen')[0] == 404
    assert 'screen_token' not in kube.external_agent_jobs.read(item['operation_id'])
