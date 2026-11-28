# 0163. The Agent Browser reaches any public host and is not a boundary

Decided on 2026-11-28 in the Agent Browser grilling (Issue #1180).

Agents must set up services that have no public API, such as an X developer app or a Google Cloud OAuth client, by driving a real browser in their Scratch Space's Execution Pod. One sign-in page alone pulls in many hosts the Scratch Space does not list (`abs.twimg.com`, `accounts.google.com`, `*.gstatic.com` and others), and the hosts change without notice.

The Agent Browser gets its own Egress proxy credential that treats its Scratch Space as allowing all hosts, whatever hosts the space itself lists. The Deployment's controls from ADR 0154 still win: where the Deployment turns off all hosts or gives the Tenant an explicit host list, the browser is held to it too, and a remote Home ceiling still applies. The gateway still refuses private, loopback, link-local and metadata addresses and still records every Host connection. Any Agent may use it once a Catalog Approval covers the built-in `browser` tools.

This is not a boundary. The browser runs in the same Execution Pod as every other command of the Scratch Space, as root, so that code can drive the browser or read its credential and reach any public host through it. Approving the `browser` tools for a Scratch Space's Node therefore means, in effect, that its code can send data to any public host.

## Considered options

- **Ask a person for each new host.** Rejected: a sign-in flow needs a dozen hosts and the questions would stop the work that was meant to need no person.
- **Bundled host lists per site.** Rejected: they go stale and cover only the sites we predicted.
- **A separate browser Pod with its own credential.** Rejected for now: it would be a real boundary, but files downloaded in the browser would no longer appear in the Scratch Space and a handover path between Pods would be needed.
- **A stored Agent Plugin running Playwright MCP.** Rejected: stdio MCP servers of Agent Plugins launch only from pinned plugin files and package indexes, not from binaries in the image; built-in tools that drive the image's Playwright MCP need no such path and keep the Catalog Approval.
