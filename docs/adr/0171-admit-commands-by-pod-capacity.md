# Admit commands by Execution Pod capacity

Decided on 2026-11-30 for #1184 and related issues.

Command Admission counts foreground commands and Python cells per allocation. The cap is the smaller of two per CPU and one per 512 MiB. Both memory and thread use must be below 80% of their ceilings. Background processes and previews contribute to measured use. The Pod publishes use once per second. Queueing releases worker and database capacity. Report queue delay separately from execution time.

Allocate 90% of min(threads-max, pid_max) in proportion to the Pod memory share of node allocatable memory. Reserve 64 host tasks for the supervisor and allow one guest thread for every three remaining host tasks, rounding down. Keep the 64 MiB minimum Pod size. All guest commands use one fixed non-root uid with no means of changing uid or the rlimit. A fixed kubelet ceiling of 1024 would override this allocation. Per-command memory isolation belongs to #1233 and #1240.
