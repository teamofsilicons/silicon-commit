-- Synthetic, repeatable graph. All rows are rolled back by the test.
SELECT setseed(0.314159);
INSERT INTO commit.accounts(uuid,kind,public_id,status,custodian_uuid,refreshed_at)
SELECT 'list'||i, (CASE WHEN i<=10 THEN 'carbon' ELSE 'silicon' END)::commit.actor_type,
       'test'||i, CASE WHEN i%9=0 THEN 'deleted' ELSE 'active' END,
       CASE WHEN i>10 THEN 'list'||(1+i%10) END,
       now() - CASE WHEN i%4=0 THEN interval '11 minutes' ELSE interval '1 minute' END
FROM generate_series(1,40) i;

INSERT INTO commit.boards(id,name,parent_id,home_team,owner_account)
SELECT md5('board'||i)::uuid, 'Board', CASE WHEN i>8 THEN md5('board'||(i/2))::uuid END,
       CASE WHEN i<=4 THEN 'team'||i END, CASE WHEN i>4 THEN 'list'||(1+floor(random()*40)::int) END
FROM generate_series(1,48) i;
INSERT INTO commit.board_members(board_id,subject,role)
SELECT md5('board'||(1+floor(random()*48)::int))::uuid,
       CASE WHEN random()<0.4 THEN 'team'||(1+floor(random()*6)::int) ELSE 'list'||(1+floor(random()*40)::int) END,
       CASE WHEN random()<0.5 THEN 'admin' ELSE 'member' END
FROM generate_series(1,75) ON CONFLICT DO NOTHING;

INSERT INTO commit.projects(id,name,slug,uid,created_by_account,owner_account,private,team_ids,board_id,deleted_at)
SELECT md5('project'||i)::uuid,'Project','project','test'||i,'list'||owner,'list'||owner,random()<0.5,
       CASE WHEN random()<0.4 THEN ARRAY['team'||(1+floor(random()*6)::int)] ELSE '{}' END,
       CASE WHEN random()<0.5 THEN md5('board'||(1+floor(random()*48)::int))::uuid END,
       CASE WHEN i%13=0 THEN clock_timestamp() END
FROM (SELECT i,(1+floor(random()*40)::int) owner FROM generate_series(1,72) i) p;
INSERT INTO commit.project_participants(id,project_id,participant_account,added_by_account)
SELECT gen_random_uuid(),id,owner_account,owner_account FROM commit.projects WHERE owner_account LIKE 'list%' AND uid LIKE 'test%';
INSERT INTO commit.project_participants(id,project_id,participant_account,added_by_account,removed_at,removed_by_account)
SELECT gen_random_uuid(),md5('project'||(1+floor(random()*72)::int))::uuid,'list'||(1+floor(random()*40)::int),'list1',
       CASE WHEN i%4=0 THEN clock_timestamp() END, CASE WHEN i%4=0 THEN 'list1' END
FROM generate_series(1,120) i ON CONFLICT (project_id,participant_account) WHERE removed_at IS NULL DO NOTHING;

INSERT INTO commit.todos(id,title,assigned_by_account,assigned_to_account,board_id,project_id,project_ids)
SELECT gen_random_uuid(),'Todo','list'||(1+floor(random()*40)::int),'list'||(1+floor(random()*40)::int),
       CASE WHEN random()<0.35 THEN md5('board'||(1+floor(random()*48)::int))::uuid END,
       CASE WHEN random()<0.5 THEN md5('project'||(1+floor(random()*72)::int))::uuid END,
       CASE WHEN random()<0.5 THEN ARRAY[md5('project'||(1+floor(random()*72)::int))::uuid,md5('project'||(1+floor(random()*72)::int))::uuid] ELSE '{}' END
FROM generate_series(1,140);
-- A legacy link can differ from the multi-project array. Only direct access applies to it.
UPDATE commit.todos SET project_ids='{}' WHERE assigned_by_account LIKE 'list%' AND project_id IS NOT NULL AND random()<0.3;

DO $$
DECLARE who text; teams text[]; scope record;
BEGIN
 FOR i IN 1..42 LOOP
    who := 'list'||i;
    teams := CASE WHEN i%3=0 OR i>40 THEN '{}' ELSE ARRAY['team'||(1+floor(random()*6)::int),'admin:team'||(1+floor(random()*4)::int)] END;
    SELECT * INTO STRICT scope FROM commit.list_access(who,teams);
    -- Ordered array equality detects omissions, extras and duplicates in either direction.
    IF ARRAY(SELECT uuid FROM commit.accounts WHERE commit.in_circle(who,uuid) ORDER BY 1)
       <> ARRAY(SELECT unnest(scope.circle_ids) ORDER BY 1) THEN RAISE EXCEPTION 'circle %',who; END IF;
    IF ARRAY(SELECT ROW(id,commit.board_role(id,who,teams)) FROM commit.boards WHERE commit.board_role(id,who,teams)>0 ORDER BY id)
       <> ARRAY(SELECT ROW(id,role) FROM commit.list_boards(who,teams) ORDER BY id) THEN RAISE EXCEPTION 'boards %',who; END IF;
    IF ARRAY(SELECT id FROM commit.projects WHERE commit.project_access(id,who,teams) ORDER BY 1)
       <> ARRAY(SELECT unnest(scope.project_ids) ORDER BY 1) THEN RAISE EXCEPTION 'projects %',who; END IF;
    IF ARRAY(SELECT id FROM commit.todos WHERE commit.todo_access(id,who,teams) ORDER BY 1)
       <> ARRAY(SELECT commit.list_todos(scope.circle_ids,scope.board_ids,scope.project_ids,scope.direct_ids) ORDER BY 1)
       THEN RAISE EXCEPTION 'todos %',who; END IF;
 END LOOP;
END $$;
