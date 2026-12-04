# Share an Outage across Runs using the same dependency

Decided on 2026-11-30 for #1184 and related issues.

This amends ADR 0129. Persist the affected Runs and a representative for each authorized dependency scope, including Pod allocation, Runner, provider quota domain, Decider, MCP endpoint and remote Node. Other Runs join without making a probe. The representative makes a real, safe retry. Transfer that responsibility when it is cancelled. Check authority before resuming. Budget and Sleep stay per Run.

For Pod and Runner outages, retry after 2, 4, 8, 16 and 32 seconds and then every 30 seconds. Other services retain the five-minute interval and plan allowances the hourly interval. Apply ±20% jitter while respecting retry-after and reset times as lower bounds. Pause at 24 hours. On recovery release parked Runs in stages, five at a time for a provider. Release the next group only after the current group's calls succeed. A paused or cancelled Run leaves its group. A renewed provider failure reopens the shared Outage. Persist wake obligations so a restart or lost notification cannot strand work.
