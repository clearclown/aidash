# 0164. A person's site sign-ins are kept and used in shared Scratch Spaces

Decided on 2026-11-28 in the Agent Browser grilling (Issue #1180).

A person signs in to a site once on the Agent Browser's screen (a Browser Handover). The owner wants later Runs for that person, including Duties that run with nobody present, to stay signed in for as long as the site allows, as a person's own browser would.

Aidash keeps a **Saved Site Sign-in** per person and Tenant: the browser's cookies and local storage only, encrypted at rest with the same Key Material as Tenant Secrets. Aidash loads it into the Execution Pod's memory when the Agent Browser starts for a Run acting for that person (their requests, their Duties, their Tenant Configurator Threads and the child Tasks of these) and saves it back when the Run ends or a Browser Handover finishes. Concurrent Runs each take a copy, and saving merges per cookie, newest first. It is never loaded for another person's Run or for a Run delegated through Federation.

Aidash sets no expiry. A Saved Site Sign-in ends when the site invalidates it, when the person deletes it for a domain, when the person leaves the Tenant, or when a Tenant Administrator deletes one person's or everyone's sign-ins without seeing them.

While it is loaded, other code in the same Scratch Space, including other people's, can read it, because the Execution Pod is shared and runs as root. The first Browser Handover screen says so once. This departs from the rule that no Tenant Secret enters an Execution Pod: a Saved Site Sign-in is not a Tenant Secret, but it is as sensitive as one.

For now this works only where the server can read the Secret Store, that is on Self-hosted Deployments. On Cloud only the Credential Broker reads it, so there a Run keeps a sign-in only until it ends, until the broker gains a read route for Saved Site Sign-ins (#1186).

## Considered options

- **Keep sign-in state only for the Run.** Rejected: every Duty would need a person to sign in again.
- **Keep it in the Scratch Space.** Rejected: it would be readable at all times, not only while a Run for the person uses it.
- **Load it only into Scratch Spaces that only this person uses.** Rejected: shared Scratch Spaces are the norm, and the owner chose reach over isolation.
