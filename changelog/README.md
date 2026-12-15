# Changelog

One file per day, named `YYYY-MM-DD.md`, recording every change merged
that day: what changed, why, and how it was verified. The workflow is in
`PLUGIN_WORKFLOW.md`; in short:

- Add a new entry to the end of the day's file (create it if it doesn't
  exist yet) in the same PR as the change.
- Never edit an earlier entry. A correction is a new entry that states
  what was wrong.
- When a change bumps `Cargo.toml`'s `version`, add a row to the table
  below.

Until 2026-12-14 these files lived in the repository root as
`CHANGELOG_YYYY-MM-DD.md`. Older entries still cite them by that name;
`CHANGELOG_2026-08-10.md` is now `changelog/2026-08-10.md`.

## Versions

The version a `.deb` reports (`dpkg-query -W slickchook`) and the day's
file where it was introduced. Newest first.

| Version | Changelog |
|---|---|
| 0.4.9 | [2026-12-15](2026-12-15.md) |
| 0.4.8 | [2026-12-14](2026-12-14.md) |
| 0.4.7 | [2026-12-14](2026-12-14.md) |
| 0.4.6 | [2026-12-14](2026-12-14.md) |
| 0.4.5 | [2026-12-14](2026-12-14.md) |
| 0.4.4 | [2026-12-14](2026-12-14.md) |
| 0.4.3 | [2026-12-14](2026-12-14.md) |
| 0.4.2 | [2026-12-14](2026-12-14.md) |
| 0.4.1 | [2026-12-14](2026-12-14.md) |
| 0.4.0 | [2026-12-14](2026-12-14.md) |
| 0.3.8 | [2026-12-14](2026-12-14.md) |
| 0.3.7 | [2026-10-26](2026-10-26.md) |
| 0.3.6 | [2026-10-26](2026-10-26.md) |
| 0.3.5 | [2026-10-25](2026-10-25.md) |
| 0.3.4 | [2026-10-25](2026-10-25.md) |
| 0.3.3 | [2026-10-25](2026-10-25.md) |
| 0.3.2 | [2026-10-15](2026-10-15.md) |
| 0.3.1 | [2026-10-15](2026-10-15.md) |
| 0.3.0 | [2026-08-06](2026-08-06.md)\* |
| 0.2.0 | [2026-07-29](2026-07-29.md) |
| 0.1.0 | [2026-07-15](2026-07-15.md) |

\* The bump to 0.3.0 is dated by its commit; that day's file doesn't
mention it.
