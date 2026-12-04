"""Deterministic Task placements for controller tests without a scheduler."""

from uuid import NAMESPACE_URL, uuid5
from task_layer import EMPTY_MANIFEST


def settings_for_task(settings):
    def identifier(kind):
        return str(uuid5(NAMESPACE_URL, kind + '/' + settings['scratch_space_id']))

    return dict(
        settings,
        placement={
            'scratch_space_id': identifier('space'),
            'task_id': identifier('task'),
            'pod_id': identifier('pod'),
            'layer_id': identifier('layer'),
            'pod_generation': 1,
            'task_generation': 1,
            'base_manifest': EMPTY_MANIFEST,
            'manifest_bytes': 2,
        },
    )


def execution_manifests(settings, config):
    from execution_pod import execution_manifests as build

    return build(settings_for_task(settings), dict(config, resolved_image_source='imageVolume'))


def task_route(path):
    task = settings_for_task({'scratch_space_id': 's'})['placement']['task_id']
    return '/v3/tasks/' + task + '/' + path


def task_body(body):
    import time
    binding = settings_for_task({'scratch_space_id': 's'})['placement']
    return dict(body, placement=binding, lease_expires_at=int(time.time()) + 30)


def runner_for_controller(controller):
    """Existing operation fixtures exercise the HTTP dispatcher with a preassigned controller."""
    from types import SimpleNamespace
    from task_pods import placement

    def request(task, path, body, dispatch):
        placement(body.pop('placement'), task)
        body.pop('lease_expires_at')
        return dispatch(controller, path, body)

    return SimpleNamespace(token='x' * 32, execution_pods=controller, task_pods=SimpleNamespace(request=request))
