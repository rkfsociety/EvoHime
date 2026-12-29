# Actions history retention

The [Actions history cleanup](../../.github/workflows/actions-history-cleanup.yml)
workflow is scheduled at minute 00 of every hour (GitHub may delay scheduled runs).
Changes to its implementation run the policy tests only; it can also be
dispatched manually (dry-run by default).

It deletes at most 600 completed runs per invocation, older than seven days
by both creation and last update. It preserves the latest five runs and most
recent successful run per workflow, live artifacts, and run IDs linked from
Markdown documentation. It never deletes GitHub releases, tags, release assets,
workflow definitions, or caches. An API failure stops the cleanup rather than
assuming missing metadata means a run is safe to remove. Run deletion also
removes its logs and expired artifacts; this is irreversible.

The batch size and schedule allow the initial backlog to drain gradually while
limiting API load. See the job summary for counts.
