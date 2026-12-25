#!/usr/bin/env python3
"""Explicit prepare/migrate/activate phases; failure leaves writers stopped for recovery."""
import argparse,hashlib,json,os,pathlib,re,shutil,subprocess,time,urllib.parse,urllib.request
p=argparse.ArgumentParser();p.add_argument('phase',choices=['prepare','migrate','activate']);p.add_argument('--directory',required=True,type=pathlib.Path);a=p.parse_args();os.umask(0o077)
base=pathlib.Path('/opt/commit/releases/public-id-f15f944');root=a.directory;stage=json.loads((base/'staged.json').read_text());image=stage['image'];assert stage['revision']=='f15f944932f5a85b89dcee7829ad228e88178b83'
if a.phase=='prepare':root.mkdir(mode=0o700,parents=True,exist_ok=False)
statefile=root/'state.json';state=json.loads(statefile.read_text()) if statefile.exists() else {'revision':stage['revision'],'phase':'initial'}
log=(root/'private.log').open('ab')
def save(phase):state['phase']=phase;statefile.write_text(json.dumps(state,indent=2))
def run(cmd,env=None,data=None):
 r=subprocess.run(cmd,input=data,stdout=subprocess.PIPE,stderr=log,env=env)
 if r.returncode:raise RuntimeError('Command failed; leave writers stopped; inspect '+str(root/'private.log'))
 return r.stdout
def inspect(name):return json.loads(run(['docker','inspect',name]))[0]
def stopped():
 if any(inspect(n)['State']['Running'] for n in ['commit-api','commit-worker']):raise RuntimeError('All Commit writers must be stopped')
def envread(path):return dict(line.split('=',1) for line in path.read_text().splitlines() if '=' in line and not line.startswith('#'))
secret_response=json.loads(run(['aws','secretsmanager','get-secret-value','--region','us-east-1','--secret-id','silicon-commit/production']));secret=json.loads(secret_response['SecretString'])
values=envread(pathlib.Path('/opt/commit/api.env'));url=urllib.parse.urlparse(values['COMMIT_DATABASE_URL']);pgimage=json.loads(run(['docker','image','inspect','postgres:18']))[0]['Id']
env=dict(os.environ,PGHOST=url.hostname,PGDATABASE=url.path[1:],PGUSER='commit_admin',PGPASSWORD=secret['db_admin_password'],PGSSLMODE='verify-full',PGSSLROOTCERT='/rds-ca.pem')
def pg(program,args,data=None):
 cmd=['docker','run','--rm','-i','--network','host','-v','/opt/commit/rds-ca.pem:/rds-ca.pem:ro']
 for k in ['PGHOST','PGDATABASE','PGUSER','PGPASSWORD','PGSSLMODE','PGSSLROOTCERT']:cmd+=['--env',k]
 return run(cmd+[pgimage,program,*args],env=env,data=data)
def sql(s):return pg('psql',['-XqAt','-v','ON_ERROR_STOP=1'],s.encode()).decode().strip()
if a.phase=='prepare':
 state['containers']={n:inspect(n) for n in ['commit-api','commit-worker']};state['secret_version']=secret_response['VersionId'];save('stopping')
 for n in state['containers']:run(['docker','stop','--time','45',n])
 stopped()
 for name in ['api.env','worker.env','rds-ca.pem']:shutil.copy2('/opt/commit/'+name,root/name)
 (root/'runtime-secret.json').write_text(secret_response['SecretString'])
 dump=pg('pg_dump',['-Fc']);pg('pg_restore',['--list'],dump);(root/'database.dump').write_bytes(dump)
 state['backup_sha256']=hashlib.sha256(dump).hexdigest()
 state['receipt_fingerprint']=sql("SET row_security=off; SELECT count(*)||':'||md5(COALESCE(string_agg((to_jsonb(r)-'expires_at')::text,'' ORDER BY id),'')) FROM commit.idempotency_records r")
 state['prepared_at']=time.time();save('backed-up-writers-stopped')
elif a.phase=='migrate':
 stopped();assert state['phase'] in ['backed-up-writers-stopped','migration-started-no-binary-only-rollback'];assert hashlib.sha256((root/'database.dump').read_bytes()).hexdigest()==state['backup_sha256']
 backup=json.loads((root/'offhost-verified.json').read_text());assert any(f['name']=='database.dump' and f['sha256']==state['backup_sha256'] for f in backup['files'])
 assert secret_response['VersionId']==state['secret_version']
 if state['phase']=='backed-up-writers-stopped':
  expiry=(base/'expire-commit-replays.sql').read_bytes()
  preview=pg('psql',['-X','-v','ON_ERROR_STOP=1'],expiry).decode();digest=re.search(r'Manifest SHA256 ([a-f0-9]{64})',preview)[1];(root/'expiry-preview.log').write_text(preview)
  save('migration-started-no-binary-only-rollback')
  applied=pg('psql',['-X','-v','ON_ERROR_STOP=1','-v','apply=true','-v','expected_digest='+digest,'-v','backup_receipt='+str(root/'database.dump')+'#sha256='+state['backup_sha256']],expiry);(root/'expiry-applied.log').write_bytes(applied)
 else:
  assert 'Authorized replay expiry committed' in (root/'expiry-applied.log').read_text()
  assert sql('SET row_security=off; SELECT count(*) FROM commit.idempotency_records WHERE expires_at>clock_timestamp()')=='0'
  assert state['receipt_fingerprint']==sql("SET row_security=off; SELECT count(*)||':'||md5(COALESCE(string_agg((to_jsonb(r)-'expires_at')::text,'' ORDER BY id),'')) FROM commit.idempotency_records r")
 migrator_url='postgres://commit_migrator:'+urllib.parse.quote(secret['db_migrator_password'],safe='')+'@'+url.hostname+':5432/'+url.path[1:]+'?sslmode=verify-full&sslrootcert=/rds-ca.pem'
 had_temp=sql("SELECT has_database_privilege('commit_migrator',current_database(),'TEMP')")=='t'
 state['migration_temp_privilege_before']=had_temp;save(state['phase'])
 database_identifier='"'+url.path[1:].replace('"','""')+'"'
 try:
  if not had_temp:sql('GRANT TEMPORARY ON DATABASE '+database_identifier+' TO commit_migrator')
  run(['docker','run','--rm','--network','host','-v','/opt/commit/rds-ca.pem:/rds-ca.pem:ro','--env','COMMIT_MIGRATOR_DATABASE_URL','--env','COMMIT_ENVIRONMENT=production','--env','COMMIT_SCHEMA_OWNER=commit_migrator',image,'commit-migrate'],env=dict(os.environ,COMMIT_MIGRATOR_DATABASE_URL=migrator_url))
 finally:
  if not had_temp:sql('REVOKE TEMPORARY ON DATABASE '+database_identifier+' FROM commit_migrator')
 assert (sql("SELECT has_database_privilege('commit_migrator',current_database(),'TEMP')")=='t')==had_temp
 for file in ['postgres_runtime_grants.sql','test_runtime_grants.sql']:pg('psql',['-X','-v','ON_ERROR_STOP=1','-v','database_name='+url.path[1:],'-v','schema_owner=commit_migrator','-v','api_role=commit_api','-v','worker_role=commit_worker'],(base/file).read_bytes())
 actual=json.loads(sql("SELECT json_object_agg(version,encode(checksum,'hex')) FROM _sqlx_migrations WHERE success"));assert actual==json.loads((base/'migration-manifest.json').read_text())
 assert state['receipt_fingerprint']==sql("SET row_security=off; SELECT count(*)||':'||md5(COALESCE(string_agg((to_jsonb(r)-'expires_at')::text,'' ORDER BY id),'')) FROM commit.idempotency_records r")
 rows=json.loads(sql("SET row_security=off; SELECT COALESCE(json_agg(json_build_object('org_id',o.org_id,'kind',m.actor_type,'old_id',m.old_id,'new_id',m.new_id)),'[]') FROM commit_private.public_id_schema_map m JOIN commit.organization_projection o USING(organization_id) WHERE m.environment_id IS NULL"));iam={(r['org_id'],r['kind'],r['old_id'],r['new_id']) for r in json.loads((base/'iam-preview-mapping.json').read_text())};assert all((r['org_id'],r['kind'],r['old_id'],r['new_id']) in iam for r in rows)
 (root/'mapped-identities.json').write_text(json.dumps(rows,indent=2));save('schema-verified-writers-stopped')
else:
 stopped();assert state['phase']=='schema-verified-writers-stopped'
 original_secret=json.loads((root/'runtime-secret.json').read_text());expected=dict(original_secret)
 for k in ['COMMIT_IAM_APP_ID','COMMIT_IAM_AUDIENCE']:
  if k in expected:
   assert expected[k]=='tos>commit';expected[k]='commit'
 assert secret==expected,'Persistent secret must be updated through the deployment account, preserving every other key'
 assert secret_response['VersionId']!=state['secret_version']
 state['new_secret_version']=secret_response['VersionId'];save('activating')
 for name in ['api','worker']:
  p=pathlib.Path('/opt/commit/'+name+'.env');lines=p.read_text().splitlines()
  lines=[line.split('=',1)[0]+'=commit' if line.split('=',1)[0] in ['COMMIT_IAM_APP_ID','COMMIT_IAM_AUDIENCE'] else line for line in lines];p.write_text('\n'.join(lines)+'\n')
  original=state['containers']['commit-'+name];cmd=['docker','run','-d','--name','commit-'+name,'--restart','unless-stopped','--network','host','--read-only','--cap-drop','ALL','--security-opt','no-new-privileges','--log-opt','max-size=10m','--log-opt','max-file=3','--env-file',str(p)]
  for m in original['Mounts']:
   assert m['Type']=='bind';cmd+=['--mount','type=bind,src='+m['Source']+',dst='+m['Destination']+('' if m['RW'] else ',readonly')]
  run(['docker','rm','commit-'+name]);run(cmd+[image,'commit-'+name])
 for _ in range(40):
  try:
   with urllib.request.urlopen('http://127.0.0.1:8080/readyz',timeout=2) as response:assert response.status==200
   break
  except Exception:time.sleep(1)
 else:raise RuntimeError('New Commit did not become ready; no automatic rollback')
 save('active-health-verified')
print(json.dumps({'phase':state['phase'],'directory':str(root),'revision':state['revision']}))
