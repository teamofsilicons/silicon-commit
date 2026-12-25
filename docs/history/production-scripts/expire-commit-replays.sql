-- September 23 owner-authorized replay invalidation. NOT executed by preparation.
-- Run only after stopping all Commit writers and verifying a fresh recoverable
-- database/configuration backup. Default is a complete ROLLBACK rehearsal.
-- Apply: psql -X -v ON_ERROR_STOP=1 -v apply=true -v expected_digest=PREVIEW_DIGEST
--   -v backup_receipt=PRIVATE_VERIFIED_RECEIPT -f expire-commit-replays.sql
\set ON_ERROR_STOP on
BEGIN;
-- Run as the database administrator. The schema owner needs TEMP only inside
-- this transaction; restore the exact original privilege before committing.
SELECT current_database() AS permission_database,
 has_database_privilege('commit_migrator',current_database(),'TEMP') AS had_temp \gset
\if :had_temp
\else
 GRANT TEMPORARY ON DATABASE :"permission_database" TO commit_migrator;
\endif
SET LOCAL ROLE commit_migrator;
SET LOCAL lock_timeout='10s';
SET LOCAL statement_timeout='120s';
LOCK TABLE commit.idempotency_records IN ACCESS EXCLUSIVE MODE;
CREATE TEMP TABLE replay_guard_state ON COMMIT DROP AS
SELECT relrowsecurity, relforcerowsecurity,
 (SELECT tgenabled FROM pg_trigger WHERE tgrelid=c.oid
  AND tgname='idempotency_records_reject_update') AS trigger_mode
FROM pg_class c WHERE oid='commit.idempotency_records'::regclass;
DO $$ BEGIN
 IF (SELECT trigger_mode FROM replay_guard_state) IS DISTINCT FROM 'O' THEN
  RAISE EXCEPTION 'Unexpected replay immutability guard; stop for review';
 END IF;
END $$;
ALTER TABLE commit.idempotency_records DISABLE ROW LEVEL SECURITY;
CREATE TEMP TABLE replay_expiry_selection ON COMMIT DROP AS
SELECT id, expires_at, created_at, to_jsonb(r) original_row,
 encode(sha256(convert_to(to_jsonb(r)::text,'UTF8')),'hex') row_sha256
FROM commit.idempotency_records r WHERE expires_at>clock_timestamp();
SELECT count(*) AS record_count,
 encode(sha256(convert_to(COALESCE(string_agg(id::text||':'||row_sha256,E'\n' ORDER BY id),''),'UTF8')),'hex') AS manifest_digest
FROM replay_expiry_selection \gset
\echo Selected :record_count replay records. Manifest SHA256 :manifest_digest
\if :{?apply}
 \if :apply
  \if :{?expected_digest}
  \else
   \echo expected_digest is required to apply the reviewed preview.
   ROLLBACK;
   \quit 2
  \endif
  \if :{?backup_receipt}
  \else
   \echo backup_receipt is required to apply the quiesced backup.
   ROLLBACK;
   \quit 2
  \endif
  SELECT set_config('commit.replay_expected_digest', :'expected_digest', true);
  SELECT set_config('commit.replay_actual_digest', :'manifest_digest', true);
  DO $$ BEGIN
   IF current_setting('commit.replay_expected_digest')<>current_setting('commit.replay_actual_digest') THEN
    RAISE EXCEPTION 'Replay inventory changed since reviewed preview';
   END IF;
  END $$;
 \endif
\endif
CREATE TABLE IF NOT EXISTS commit_private.public_id_replay_invalidation_20260923 (
 id uuid PRIMARY KEY, original_row jsonb NOT NULL, row_sha256 text NOT NULL,
 expired_at timestamptz NOT NULL, backup_receipt text NOT NULL
);
REVOKE ALL ON commit_private.public_id_replay_invalidation_20260923 FROM PUBLIC;
CREATE TEMP TABLE replay_cutoff ON COMMIT DROP AS SELECT clock_timestamp() cutoff;
DO $$ BEGIN
 IF EXISTS(SELECT 1 FROM replay_expiry_selection,replay_cutoff WHERE created_at>=cutoff) THEN
  RAISE EXCEPTION 'Cutoff does not preserve expiry ordering';
 END IF;
END $$;
\if :{?backup_receipt}
 SELECT set_config('commit.replay_backup_receipt', :'backup_receipt', true);
\else
 SELECT set_config('commit.replay_backup_receipt', 'ROLLBACK rehearsal only', true);
\endif
INSERT INTO commit_private.public_id_replay_invalidation_20260923
SELECT id,original_row,row_sha256,cutoff,current_setting('commit.replay_backup_receipt')
FROM replay_expiry_selection CROSS JOIN replay_cutoff;
ALTER TABLE commit.idempotency_records DISABLE TRIGGER idempotency_records_reject_update;
UPDATE commit.idempotency_records r SET expires_at=cutoff
FROM replay_expiry_selection s,replay_cutoff
WHERE r.id=s.id AND r.expires_at=s.expires_at
 AND encode(sha256(convert_to(to_jsonb(r)::text,'UTF8')),'hex')=s.row_sha256;
DO $$ BEGIN
 IF EXISTS(SELECT 1 FROM replay_expiry_selection s LEFT JOIN commit.idempotency_records r ON r.id=s.id
   WHERE r.id IS NULL OR (to_jsonb(r)-'expires_at')<>(s.original_row-'expires_at')
     OR r.expires_at<>(SELECT cutoff FROM replay_cutoff)) THEN
  RAISE EXCEPTION 'Receipt retention verification failed';
 END IF;
 IF EXISTS(SELECT 1 FROM commit.idempotency_records WHERE expires_at>clock_timestamp()) THEN
  RAISE EXCEPTION 'Live replay records remain';
 END IF;
END $$;
SET CONSTRAINTS ALL IMMEDIATE;
ALTER TABLE commit.idempotency_records ENABLE TRIGGER idempotency_records_reject_update;
DO $$ BEGIN
 IF (SELECT relrowsecurity FROM replay_guard_state) THEN
  ALTER TABLE commit.idempotency_records ENABLE ROW LEVEL SECURITY;
 END IF;
 IF EXISTS(SELECT 1 FROM replay_guard_state s JOIN pg_class c ON c.oid='commit.idempotency_records'::regclass
   WHERE s.relrowsecurity<>c.relrowsecurity OR s.relforcerowsecurity<>c.relforcerowsecurity) THEN
  RAISE EXCEPTION 'Replay RLS restoration failed';
 END IF;
END $$;
RESET ROLE;
\if :had_temp
\else
 REVOKE TEMPORARY ON DATABASE :"permission_database" FROM commit_migrator;
\endif
SELECT has_database_privilege('commit_migrator',current_database(),'TEMP')=:'had_temp'::boolean AS temp_restored \gset
\if :temp_restored
\else
 ROLLBACK;
 \quit 2
\endif
\if :{?apply}
 \if :apply
  COMMIT;
  \echo Authorized replay expiry committed; retain the private backup and manifest.
 \else
  ROLLBACK;
 \endif
\else
 ROLLBACK;
 \echo Rehearsal rolled back. No records expired.
\endif
