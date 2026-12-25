# One-time production scripts

Scripts that were run once against Commit's production server and were kept outside this repository until
2026-12-26. They are unchanged from the operator's copies. **Do not run them again:** they are pinned to old images,
old server paths and a database that has since been retired. They read credentials from AWS Secrets Manager when they
run and contain none.

| script | when | what it did |
| --- | --- | --- |
| [`clean-commit-testing-worlds.sql`](clean-commit-testing-worlds.sql) | 2026-09-23 | Erased the 13 testing environments. This copy ends in `ROLLBACK`, its default |
| [`rehearse-commit-public-ids.py`](rehearse-commit-public-ids.py) | 2026-09-23 | Rehearsed migration 0032 on an isolated restored copy of the database |
| [`expire-commit-replays.sql`](expire-commit-replays.sql) | 2026-09-23 | Expired outstanding replay records before migration 0032, keeping the originals in `commit_private.public_id_replay_invalidation_20260923` |
| [`cutover-commit-public-ids.py`](cutover-commit-public-ids.py) | 2026-09-23 | Backed up, migrated and activated Commit 0.3.0 |
| [`commit-install-coordinated.sh`](commit-install-coordinated.sh) | 2026-10-03 | Installed the 0.4.0 image after checking the recovery backups |

The September 23 work is described in [`PUBLIC_ID_MIGRATION.md`](../PUBLIC_ID_MIGRATION.md) and its
[verification report](../aws/verification-public-identifiers-2026-09-23.md).
