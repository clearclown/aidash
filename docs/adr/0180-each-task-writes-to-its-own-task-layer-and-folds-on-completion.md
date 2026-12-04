# Each Task writes to its own Task Layer and Folds on completion

Decided on 2026-12-02 for #1233 and #1240 (decisions 2–4 and 12). Amends [ADR 0162](0162-each-node-has-a-shared-scratch-space.md).

Every Task writes to its own **Task Layer**, over a read-only **Space Base**. This applies to Root Tasks, child Tasks and every item of a fan-out. System changes such as `apt install` stay in the layer, so they have exactly one author.

A child's layer starts from the Space Base plus its parent's delta at that moment.

When a Task completes, its layer is **Folded**:

- a child Task Folds into its parent's layer, at the parent's next Stint start;
- a Task without a parent Folds its Thread or Duty directory into the Space Base.

Fold compares each path against the ancestor the Task started from. It uses the same conflict and merge engine as Drive publication ([ADR 0182](0182-drive-publication-checks-what-was-read-and-merges-by-file-kind.md)). Paths that cannot merge stay in the layer and are reported in the Completion Message.

A Fold leaves out:

- `.gitignore`d paths;
- `node_modules`, `target`, `.venv`, `__pycache__`, `dist`, `build` and `.cache`.

A Fold over 2 GiB or 50,000 files stops and points to the Drive.

Failed and cancelled Tasks do not Fold.

At each Stint start, a running Task takes in newer Space Base changes for paths it has not touched. A conflict on a path it changed keeps the Task pinned and tells the Agent.

The **Shared Directory** (`/work/shared`) and Agent Plugin data are shared the same way: last writer wins at Fold, and nothing is shared live.

Nothing removes a layer on a timer:

- An open Task keeps its layer.
- An ended Task keeps only what it could not Fold, until a Thread participant clears it or the Thread is deleted.
- Regenerable trees are removed at Task end.

## Considered options

- **Keep one shared filesystem and let Tasks coordinate (ADR 0162).** About 30 Runs in one Thread raced on files, runtimes and change tracking (#1178, #1184). A starting directory enforces nothing.
- **One layer per Root Task tree.** Children and fan-out items run concurrently, so they would race inside the tree.
- **One layer per Run.** Work would not carry across Stints and resumes.
- **Make a running Task see other Tasks' changes immediately.** That is the shared filesystem again. Taking changes in at Stint boundaries never moves a file under a running command.

## Consequences

- The isolation is an integrity boundary, not a read wall. Members of a Scratch Space may still read every layer. ADR 0162's copy rule applies to Task Layers: a copy into a layer needs read authority for everyone who may use the space.
- Exact System Change attribution comes from the layer, not from a scan (#1184).
- Collaboration between Tasks that run at the same time goes through the Drive or messages.
