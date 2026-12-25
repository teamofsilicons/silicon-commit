-- One-time authorized all-testing reset; DEFAULT ROLLBACK.
-- Stop Commit API/worker and verify the fresh backup and IAM retirement first.
-- Uses the existing test erasure helper; never deletes content by guessed IDs.
\set ON_ERROR_STOP on
BEGIN;
SET LOCAL lock_timeout = '10s';
SET LOCAL statement_timeout = '120s';
SET LOCAL row_security = off;
CREATE TEMP TABLE reset_worlds(id uuid PRIMARY KEY) ON COMMIT DROP;
INSERT INTO reset_worlds VALUES
 ('01a08fb6-a22d-7eb0-958e-097441a01a56'),
 ('01a085cb-389d-7672-81a7-566ea5b9d43e'),
 ('01a07ebd-f5b1-7481-92f6-0e6550292eb6'),
 ('01a0a0fe-65ce-77b0-a102-b54e71ce30c2'),
 ('01a09fe9-370e-7882-a4bb-63a15a92d458'),
 ('01a0908d-ceff-7fe0-bf1a-0f2c646bef97'),
 ('01a09fcd-9456-7520-8ce3-1dc2b8c4f2b1'),
 ('01a0a247-488b-7de0-85ef-3d02e09fef37'),
 ('01a0a1a9-5c12-7753-9525-48ee697b52c7'),
 ('01a0a19a-79ee-7f91-84f5-1d1484e8bf82'),
 ('01a0a1c9-fa5c-7c23-9646-8e51d9cc6313'),
 ('036b5c48-0aaf-4bdf-83ca-8f1928b88d55'),
 ('e465b7d8-c1f2-47c0-a90c-075322aa2e31');
CREATE TEMP TABLE reset_organizations ON COMMIT DROP AS
 SELECT storage_organization_id id FROM commit.testing_organizations
 WHERE environment_id IN (SELECT id FROM reset_worlds);
CREATE TEMP TABLE reset_production_guard(
 relation regclass PRIMARY KEY, predicate text NOT NULL, row_count bigint NOT NULL, fingerprint text NOT NULL
) ON COMMIT DROP;
DO $$
DECLARE target record; predicate text; total bigint; digest text; world uuid;
BEGIN
 -- Freeze every Commit table before checking the manifest/protected rows.
 FOR target IN SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
  WHERE n.nspname='commit' AND c.relkind IN ('r','p') AND NOT c.relispartition ORDER BY c.oid
 LOOP EXECUTE format('LOCK TABLE %s IN ACCESS EXCLUSIVE MODE',target.oid::regclass); END LOOP;
 IF EXISTS((SELECT environment_id FROM commit.testing_environments EXCEPT SELECT id FROM reset_worlds)
  UNION ALL (SELECT id FROM reset_worlds EXCEPT SELECT environment_id FROM commit.testing_environments)) THEN
  RAISE EXCEPTION 'testing environment inventory changed; regenerate reviewed manifest';
 END IF;
 IF EXISTS(SELECT 1 FROM commit.honeycomb_environments WHERE state='pending') THEN
  RAISE EXCEPTION 'pending Honeycomb lifecycle must finish first';
 END IF;
 IF EXISTS(SELECT 1 FROM commit.organization_projection o JOIN reset_organizations r ON r.id=o.organization_id
  WHERE o.environment_id IS NULL OR o.environment_id NOT IN (SELECT id FROM reset_worlds)) THEN
  RAISE EXCEPTION 'test mapping reaches production or an unreviewed world';
 END IF;
 IF EXISTS(SELECT 1 FROM commit.testing_environments WHERE environment_id IN (SELECT id FROM reset_worlds)
  AND iam_environment_id IS NOT NULL AND iam_environment_id<>environment_id) THEN
  RAISE EXCEPTION 'unexpected IAM environment association';
 END IF;
 FOR target IN SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
  WHERE n.nspname='commit' AND c.relkind IN ('r','p') AND NOT c.relispartition ORDER BY c.oid
 LOOP
  predicate:='true';
  IF EXISTS(SELECT 1 FROM pg_attribute WHERE attrelid=target.oid AND attname='organization_id' AND NOT attisdropped) THEN
   predicate:=predicate||' AND (organization_id IS NULL OR organization_id NOT IN (SELECT id FROM reset_organizations))';
  END IF;
  IF EXISTS(SELECT 1 FROM pg_attribute WHERE attrelid=target.oid AND attname='environment_id' AND NOT attisdropped) THEN
   predicate:=predicate||' AND (environment_id IS NULL OR environment_id NOT IN (SELECT id FROM reset_worlds))';
  END IF;
  EXECUTE format('SELECT count(*),md5(COALESCE(string_agg(md5(to_jsonb(t)::text),'''' ORDER BY to_jsonb(t)::text),'''')) FROM %s t WHERE %s',target.oid::regclass,predicate) INTO total,digest;
  INSERT INTO reset_production_guard VALUES(target.oid::regclass,predicate,total,digest);
 END LOOP;
 FOR world IN SELECT id FROM reset_worlds ORDER BY id LOOP
  PERFORM commit_private.erase_testing_data(world);
 END LOOP;
 -- Preserve recovery tombstones and existing deadlines rather than bypass purge.
 UPDATE commit.testing_environments SET status='deleted',
  deleted_at=COALESCE(deleted_at,clock_timestamp()),
  purge_after=CASE WHEN iam_environment_id IS NULL THEN COALESCE(purge_after,clock_timestamp()+interval '30 days') ELSE purge_after END,
  version=version+1,updated_at=clock_timestamp()
 WHERE environment_id IN (SELECT id FROM reset_worlds);
 IF EXISTS(SELECT 1 FROM commit.testing_organizations WHERE environment_id IN (SELECT id FROM reset_worlds))
  OR EXISTS(SELECT 1 FROM commit.organization_projection WHERE environment_id IN (SELECT id FROM reset_worlds))
  OR EXISTS(SELECT 1 FROM commit.testing_environments WHERE status<>'deleted') THEN
  RAISE EXCEPTION 'test data or active environment remains';
 END IF;
 FOR target IN SELECT * FROM reset_production_guard LOOP
  EXECUTE format('SELECT count(*),md5(COALESCE(string_agg(md5(to_jsonb(t)::text),'''' ORDER BY to_jsonb(t)::text),'''')) FROM %s t WHERE %s',target.relation,target.predicate) INTO total,digest;
  IF total<>target.row_count OR digest<>target.fingerprint THEN
   RAISE EXCEPTION 'protected production data changed in %',target.relation;
  END IF;
 END LOOP;
END $$;
SET CONSTRAINTS ALL IMMEDIATE;
SELECT json_build_object('worlds',13,'remaining_test_organizations',(SELECT count(*) FROM commit.testing_organizations),
 'active_test_environments',(SELECT count(*) FROM commit.testing_environments WHERE status='active'),
 'production_guard_tables',(SELECT count(*) FROM reset_production_guard),
 'protected_fingerprints',(SELECT json_agg(json_build_object('relation',relation::text,'rows',row_count,'fingerprint',fingerprint) ORDER BY relation::text) FROM reset_production_guard));
ROLLBACK;
