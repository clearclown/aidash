"""Handover token files for the Pod's one shared websockify.

websockify's `TokenFile` plugin reads every file of the token directory on each connection;
each line is `<token>: <host>:<port>`. A token therefore opens exactly one Run's VNC server,
and removing the file revokes it."""
import os
import re
import secrets

ROOT = '/tmp/aidash-browser'
TOKEN_DIR = ROOT + '/tokens'
TOKEN_PATTERN = re.compile(r'[A-Za-z0-9_-]{32,128}')
RUN_PATTERN = re.compile(r'[A-Za-z0-9_-]{1,64}')


def new_token():
    return secrets.token_urlsafe(32)


def check_run_id(run_id):
    if not isinstance(run_id, str) or not RUN_PATTERN.fullmatch(run_id):
        raise ValueError('invalid run_id')
    return run_id


def token_path(run_id, token_dir=TOKEN_DIR):
    return os.path.join(token_dir, check_run_id(run_id) + '.tok')


def write_token(run_id, token, vnc_port, token_dir=TOKEN_DIR):
    """Map `token` to `127.0.0.1:vnc_port` (mode 0600, replaced atomically)."""
    if not isinstance(token, str) or not TOKEN_PATTERN.fullmatch(token):
        raise ValueError('invalid handover token')
    if type(vnc_port) is not int or not 1024 <= vnc_port <= 65535:
        raise ValueError('invalid VNC port')
    os.makedirs(token_dir, mode=0o700, exist_ok=True)
    path = token_path(run_id, token_dir)
    temporary = path + '.new'
    fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, 'w', encoding='ascii') as file:
        file.write('%s: 127.0.0.1:%d\n' % (token, vnc_port))
    os.replace(temporary, path)
    return path


def remove_token(run_id, token_dir=TOKEN_DIR):
    """Revoke a Run's token; absent files are fine."""
    for path in (token_path(run_id, token_dir), token_path(run_id, token_dir) + '.new'):
        try:
            os.unlink(path)
        except FileNotFoundError:
            pass
