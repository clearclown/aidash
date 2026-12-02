"""Tab cap for the Agent Browser: at most MAX_TABS page targets per Run."""
import json
import re
import urllib.request

MAX_TABS = 5
# Loopback only: never through an HTTP_PROXY of the environment.
_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def open_local(url, timeout=5):
    return _OPENER.open(url, timeout=timeout)


def cap_tabs(known, current, limit=MAX_TABS):
    """Decide which tabs to close.

    `known` is the ids seen so far, oldest first; `current` the ids that exist now (any order).
    Returns `(order, close)`: the new oldest-first order of the surviving ids, and the newest
    ids above `limit` to close. The oldest tabs are kept, so the page the Agent was working on
    is not the one that goes."""
    live = set(current)
    order = [tab for tab in known if tab in live]
    order += [tab for tab in current if tab not in set(order)]
    close = order[limit:] if len(order) > limit else []
    return order[:limit], close


def notice(closed, limit=MAX_TABS):
    return 'Closed %d newest tab%s: at most %d tabs per Run.' % (closed, '' if closed == 1 else 's', limit)


def page_ids(cdp_port, timeout=5):
    """Ids of the page targets Chromium reports on its DevTools HTTP endpoint."""
    with open_local('http://127.0.0.1:%d/json/list' % cdp_port, timeout) as response:
        targets = json.load(response)
    return [target['id'] for target in targets if target.get('type') == 'page']


def close_page(cdp_port, target_id, timeout=5):
    if not re.fullmatch(r'[A-Za-z0-9]{1,64}', target_id):
        raise ValueError('invalid target id')
    with open_local('http://127.0.0.1:%d/json/close/%s' % (cdp_port, target_id), timeout):
        pass
