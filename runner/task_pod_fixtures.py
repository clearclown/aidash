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
