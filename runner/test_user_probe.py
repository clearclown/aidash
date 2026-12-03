import errno
from unittest.mock import patch

from user_probe import fork_denied_within, process_limit_locked


def test_process_limit_locked_reports_a_ceiling_that_cannot_be_raised():
    with patch('user_probe.resource.setrlimit', side_effect=PermissionError):
        assert process_limit_locked(128, 128) is True
    assert process_limit_locked(128, 128) is False
    assert process_limit_locked(129, 128) is False
    assert process_limit_locked(-1, -1) is False


def test_fork_probe_stops_at_the_guest_ceiling():
    with patch('user_probe.subprocess.Popen', side_effect=OSError(errno.EAGAIN, 'limit')):
        assert fork_denied_within(4) is True
    with patch('user_probe.subprocess.Popen'):
        assert fork_denied_within(4) is False
    assert fork_denied_within(0) is False
