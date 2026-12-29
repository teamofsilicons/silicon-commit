-- Start at the caller's grants and walk down the tree, rather than walking up
-- from every board. Keep the strongest role when several paths reach a board.
CREATE INDEX boards_owner ON commit.boards(owner_account);
CREATE INDEX board_members_subject ON commit.board_members(subject);

CREATE FUNCTION commit.list_boards(account text, groups text[])
RETURNS TABLE(id uuid, role integer) LANGUAGE sql STABLE ROWS 10
SET search_path=pg_catalog,pg_temp AS $$
 WITH RECURSIVE grants AS (
   SELECT b.id, 2 AS role FROM commit.boards b WHERE b.owner_account=account
   UNION ALL SELECT b.id, 1 FROM commit.boards b WHERE b.home_team=ANY(groups)
   UNION ALL SELECT b.id, 2 FROM commit.boards b WHERE b.home_team=ANY(
     ARRAY(SELECT substr(g,7) FROM unnest(groups) g WHERE g LIKE 'admin:%'))
   UNION ALL SELECT m.board_id, CASE WHEN m.role='admin' THEN 2 ELSE 1 END
     FROM commit.board_members m WHERE m.subject=ANY(array_prepend(account,groups))
 ), inherited AS (
   SELECT * FROM grants
   UNION SELECT b.id, p.role FROM inherited p JOIN commit.boards b ON b.parent_id=p.id
 )
 SELECT i.id, max(i.role) FROM inherited i GROUP BY i.id
$$;

-- Only these accounts can be in the circle. Let the single-item policy check
-- status and custody freshness, including when the caller is a Silicon.
CREATE FUNCTION commit.list_circle(account text) RETURNS SETOF text LANGUAGE sql STABLE ROWS 10
SET search_path=pg_catalog,pg_temp AS $$
 WITH candidates AS (
   SELECT account AS id UNION SELECT commit.current_custodian(account)
   UNION SELECT uuid FROM commit.accounts WHERE custodian_uuid IN (account,commit.current_custodian(account))
 )
 SELECT id FROM candidates WHERE commit.in_circle(account,id)
$$;

CREATE FUNCTION commit.list_access(account text, groups text[])
RETURNS TABLE(circle_ids text[], board_ids uuid[], project_ids uuid[], direct_ids uuid[])
LANGUAGE sql STABLE ROWS 1 SET search_path=pg_catalog,pg_temp AS $$
 WITH scope AS MATERIALIZED (
   SELECT ARRAY(SELECT commit.list_circle(account)) AS circle,
          ARRAY(SELECT id FROM commit.list_boards(account,groups)) AS boards
 ), direct AS MATERIALIZED (
   SELECT p.id FROM commit.projects p WHERE p.deleted_at IS NULL AND NOT p.private
     AND p.owner_account=ANY(ARRAY(SELECT unnest(circle) FROM scope))
   UNION
   SELECT m.project_id FROM commit.project_participants m JOIN commit.projects p ON p.id=m.project_id
    WHERE m.removed_at IS NULL AND p.deleted_at IS NULL AND m.participant_account=ANY(ARRAY(
      SELECT account UNION ALL SELECT uuid FROM commit.accounts
       WHERE custodian_uuid=account AND commit.current_custodian(uuid)=account))
 ), visible AS (
   SELECT id FROM direct
   UNION SELECT p.id FROM commit.projects p WHERE p.deleted_at IS NULL
     AND (p.team_ids && groups OR p.board_id=ANY(ARRAY(SELECT unnest(boards) FROM scope)))
 )
 SELECT circle, boards, ARRAY(SELECT id FROM visible), ARRAY(SELECT id FROM direct) FROM scope
$$;

-- The legacy project_id grants only personal access. Team and board access
-- applies to the multi-project array (see the two overloads of todo_access).
CREATE FUNCTION commit.list_todos(circle text[], boards uuid[], projects uuid[], direct uuid[])
RETURNS SETOF uuid LANGUAGE sql STABLE ROWS 100 SET search_path=pg_catalog,pg_temp AS $$
 SELECT t.id FROM commit.todos t WHERE t.deleted_at IS NULL AND (
   t.assigned_by_account=ANY(circle) OR t.assigned_to_account=ANY(circle)
   OR t.board_id=ANY(boards) OR t.project_ids && projects OR t.project_id=ANY(direct))
$$;
