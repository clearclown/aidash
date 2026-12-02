"""A local forward proxy that adds the Egress gateway credential for the Agent Browser.

Chromium cannot send proxy credentials from `--proxy-server`, so it talks to this proxy on
127.0.0.1 and the proxy relays every connection to the Egress gateway with
`Proxy-Authorization: Basic aidash:<credential>`. The credential stays in this process.

The proxy is one asyncio loop (one thread, no per-connection threads), so a busy page cannot
exhaust the Pod's process limit.
"""
import asyncio
import base64

HEAD_LIMIT = 65536
# Hop-by-hop headers that would let the browser keep one connection for several
# requests; each plain-HTTP request must carry the credential, so it gets its own connection.
_STRIPPED = (b'proxy-authorization', b'proxy-connection', b'connection')


def basic_credential(credential):
    """The `Proxy-Authorization` value for the gateway: user `aidash` and `credential`."""
    return 'Basic ' + base64.b64encode(('aidash:' + credential).encode('ascii')).decode('ascii')


def rewrite_head(head, authorization):
    """Add the credential to a proxy request head (bytes up to and including the blank line).

    Any `Proxy-Authorization` the client sent is replaced. A `CONNECT` tunnel is one request, so
    its head only gains the credential. A plain request is also forced to `Connection: close`
    so that no later request on the same client connection can reach the gateway without it."""
    if not head.endswith(b'\r\n\r\n'):
        raise ValueError('incomplete request head')
    lines = head[:-4].split(b'\r\n')
    request_line, headers = lines[0], lines[1:]
    if len(request_line.split(b' ')) != 3:
        raise ValueError('invalid request line')
    kept = [line for line in headers if line.split(b':', 1)[0].strip().lower() not in _STRIPPED]
    kept.append(b'Proxy-Authorization: ' + authorization.encode('ascii'))
    if request_line.split(b' ', 1)[0].upper() != b'CONNECT':
        kept.append(b'Connection: close')
    return b'\r\n'.join([request_line, *kept]) + b'\r\n\r\n'


async def _pipe(reader, writer):
    try:
        while True:
            data = await reader.read(65536)
            if not data:
                break
            writer.write(data)
            await writer.drain()
    except (ConnectionError, asyncio.CancelledError, OSError):
        pass
    finally:
        try:
            writer.close()
        except OSError:
            pass


async def handle(reader, writer, gateway, authorization):
    """Relay one browser connection to the gateway `(host, port)`."""
    upstream_writer = None
    try:
        head = await asyncio.wait_for(reader.readuntil(b'\r\n\r\n'), 30)
        upstream_reader, upstream_writer = await asyncio.wait_for(asyncio.open_connection(*gateway), 15)
        upstream_writer.write(rewrite_head(head, authorization))
        await upstream_writer.drain()
        await asyncio.gather(_pipe(reader, upstream_writer), _pipe(upstream_reader, writer))
    except (ValueError, OSError, asyncio.IncompleteReadError, asyncio.LimitOverrunError, asyncio.TimeoutError):
        try:
            writer.write(b'HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n')
            await writer.drain()
        except OSError:
            pass
    finally:
        for stream in (writer, upstream_writer):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass


async def start(gateway, credential, host='127.0.0.1', port=0):
    """Listen on `host:port` (0 picks a free port); returns the asyncio server."""
    authorization = basic_credential(credential)

    async def client(reader, writer):
        await handle(reader, writer, gateway, authorization)

    return await asyncio.start_server(client, host, port, limit=HEAD_LIMIT)
