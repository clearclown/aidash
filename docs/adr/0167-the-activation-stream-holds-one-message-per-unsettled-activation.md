# The activation stream holds one message per unsettled activation

Decided on 2026-11-29 in the #1203 grilling. After about 1,000 Runs were handed to one Node at once, the JetStream activation stream filled to its 1 GiB limit and stayed full for more than a day. The publisher sent every published, unclaimed `run_activations` row again every five seconds, each time under a new `Nats-Msg-Id`, so JetStream's duplicate check never applied. Once more than about 140 rows were waiting (the consumer acknowledged about 28 messages per second), the stream grew faster than it drained. One row was sent about 1,110 times. Rows of Runs that had ended stayed `pending`, because only a worker that consumed one of their messages could settle them. That kept the republishing going. Delivery fell back to database recovery without any signal. The 1 GiB limit (`AIDASH_ACTIVATION_MAX_BYTES`) did not meet ADR 0146: when it was hit, every refused publish looked like any other broker error.

## Decisions

- **A row has at most one live message in the stream.** A publish ack's stream sequence and the stream's creation time are stored on the row. A published row that nobody has claimed is sent again only when its message is provably gone: the stream's first sequence has passed it (consumed, expired or purged), or the stream was created again. The publisher reads the stream every 30 seconds to find out. Until it does, database recovery delivers the Run, as it does whenever the transport fails.
- **Rows that need no work are settled before they are published.** Before choosing rows to send, the publisher settles due rows the way a claim would: `run_removed`, `terminal` or `newer_transition`. It reads the Run without locking it, so it cannot deadlock with a claim, which locks the Run before the row.
- **The activation stream has no byte or age limit.** Its size follows the number of unsettled rows, which the database bounds. At about 350 bytes per message, a stream of 1 GiB would need about three million unsettled rows. The database stays the authority, so a message that expires adds nothing. `AIDASH_ACTIVATION_MAX_BYTES`, `AIDASH_ACTIVATION_MAX_AGE_SECONDS` and their Helm values are removed. Provisioning lifts the limits of an existing stream in place, and the runtime refuses a stream that still has them.
- **The operator sees the stream.** Gauges report its messages, its bytes, the age of its oldest message and the consumer's backlog. The publish error counter is labeled `backpressured`, `timeout` or `unavailable`.

## Considered Options

- **Stop re-notifying and leave every lost message to recovery.** This is the simplest option, but recovery scans pick up only Runs without a live lease, every five seconds. A lost message would cost every wait and wake-up up to a full scan interval, and nothing would show that messages were being lost.
- **Back off re-notification, for example from 5 seconds to 5 minutes.** Rejected. It slows the growth but still keeps several messages per row, so the stream's size still depends on how far the consumer lags.
- **Keep the 1 GiB limit as a safety net that names itself when hit.** Rejected. With one message per row the limit protects nothing the database does not already bound. A full stream would stop event delivery again, only with a clearer message.
- **Settle a Run's rows in the trigger that ends the Run.** Rejected as the only mechanism. It settles a Run that ends at once, but not rows superseded by a newer transition. Settling before publishing covers both cases in the one place that already applies a claim's rules.

## Consequences

- Event delivery resumes on its own after a burst: the stream holds at most as many messages as there are unsettled rows, and rows of ended Runs leave it.
- A message lost by the broker is sent again within one stream read (30 seconds). Recovery covers the gap.
- A stream that filled under the old behavior is cleared by hand with `nats stream purge` (see the operations doc). Nothing is lost, because the database holds every obligation.
- Consumer throughput (about 28 acknowledgements per second, measured while every slot held its step) is not changed here. It is measured again after this change.
- Applies ADR 0146 to the activation stream.
