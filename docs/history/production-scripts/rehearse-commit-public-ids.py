#!/usr/bin/env python3
"""Host-only restored-copy rehearsal. Never stops or mutates the serving Commit DB."""
import hashlib,json,os,pathlib,re,subprocess,time,urllib.parse
os.umask(0o077)
root=pathlib.Path('/opt/commit/releases/public-id-f15f944');runroot=root/('rehearsal-'+str(time.time_ns()));runroot.mkdir(mode=0o700)
log=(runroot/'private.log').open('wb')
def run(args,*,env=None,data=None):
 r=subprocess.run(args,input=data,stdout=subprocess.PIPE,stderr=log,env=env)
 if r.returncode:raise RuntimeError('Operator command failed; inspect private log: '+str(runroot))
 return r.stdout
stage=json.loads((root/'staged.json').read_text());image=stage['image'];assert stage['revision']=='f15f944932f5a85b89dcee7829ad228e88178b83'
values={}
for line in pathlib.Path('/opt/commit/api.env').read_text().splitlines():
 if '=' in line and not line.startswith('#'):k,v=line.split('=',1);values[k]=v
url=urllib.parse.urlparse(values['COMMIT_DATABASE_URL'])
secret=json.loads(json.loads(run(['aws','secretsmanager','get-secret-value','--region','us-east-1','--secret-id','silicon-commit/production']))['SecretString'])
pgimage=json.loads(run(['docker','image','inspect','postgres:18']))[0]['Id']
env=dict(os.environ,PGHOST=url.hostname,PGDATABASE=url.path[1:],PGUSER='commit_admin',PGPASSWORD=secret['db_admin_password'],PGSSLMODE='verify-full',PGSSLROOTCERT='/rds-ca.pem')
def livepg(program,args,data=None):
 cmd=['docker','run','--rm','-i','--network','host','-v','/opt/commit/rds-ca.pem:/rds-ca.pem:ro']
 for k in ['PGHOST','PGDATABASE','PGUSER','PGPASSWORD','PGSSLMODE','PGSSLROOTCERT']:cmd+=['--env',k]
 return run(cmd+[pgimage,program,*args],env=env,data=data)
dump=livepg('pg_dump',['-Fc']);(runroot/'database.dump').write_bytes(dump);livepg('pg_restore',['--list'],dump)
ledger=json.loads(livepg('psql',['-XAt','-v','ON_ERROR_STOP=1','-c',"SELECT json_agg(json_build_object('version',version,'checksum',encode(checksum,'hex'),'success',success) ORDER BY version) FROM _sqlx_migrations"]))
expected=json.loads((root/'migration-manifest.json').read_text())
assert len(ledger)==31 and all(r['success'] and expected[str(r['version'])]==r['checksum'] for r in ledger)
name='commit-id-rehearsal-'+str(time.time_ns());passed=False
try:
 run(['docker','run','-d','--name',name,'--network','none','--memory','384m','--cpus','1','--env','POSTGRES_HOST_AUTH_METHOD=trust',pgimage])
 for _ in range(60):
  if subprocess.run(['docker','exec',name,'pg_isready','-U','postgres'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode==0:break
  time.sleep(1)
 else:raise RuntimeError('Isolated PostgreSQL did not become ready')
 def sql(s,user='postgres'):
  return run(['docker','exec','-i',name,'psql','-XAt','-U',user,'-d','rehearsal','-v','ON_ERROR_STOP=1'],data=s.encode()).decode().strip()
 run(['docker','exec',name,'psql','-U','postgres','-v','ON_ERROR_STOP=1','-c','CREATE ROLE commit_migrator LOGIN; CREATE ROLE commit_admin LOGIN; CREATE ROLE commit_api LOGIN; CREATE ROLE commit_worker LOGIN;'])
 run(['docker','exec',name,'createdb','-U','postgres','-O','commit_migrator','rehearsal'])
 run(['docker','exec','-i',name,'pg_restore','-U','postgres','--exit-on-error','-d','rehearsal'],data=dump)
 before=sql("SELECT count(*)||':'||md5(COALESCE(string_agg((to_jsonb(r)-'expires_at')::text,'' ORDER BY id),'')) FROM commit.idempotency_records r")
 expiry=(root/'expire-commit-replays.sql').read_bytes()
 preview=run(['docker','exec','-i',name,'psql','-X','-U','commit_migrator','-d','rehearsal'],data=expiry).decode()
 digest=re.search(r'Manifest SHA256 ([a-f0-9]{64})',preview)[1]
 run(['docker','exec','-i',name,'psql','-X','-U','commit_migrator','-d','rehearsal','-v','apply=true','-v','expected_digest='+digest,'-v','backup_receipt=isolated-restored-copy'],data=expiry)
 run(['docker','run','--rm','--network','container:'+name,'--env','COMMIT_ENVIRONMENT=test','--env','COMMIT_MIGRATOR_DATABASE_URL=postgres://commit_migrator@127.0.0.1:5432/rehearsal?sslmode=disable','--env','COMMIT_SCHEMA_OWNER=commit_migrator',image,'commit-migrate'])
 after=sql("SELECT count(*)||':'||md5(COALESCE(string_agg((to_jsonb(r)-'expires_at')::text,'' ORDER BY id),'')) FROM commit.idempotency_records r");assert before==after
 actual=json.loads(sql("SELECT json_object_agg(version,encode(checksum,'hex')) FROM _sqlx_migrations WHERE success"));assert actual==expected
 for file in ['postgres_runtime_grants.sql','test_runtime_grants.sql']:
  run(['docker','exec','-i',name,'psql','-X','-U','postgres','-d','rehearsal','-v','ON_ERROR_STOP=1','-v','database_name=rehearsal','-v','schema_owner=commit_migrator','-v','api_role=commit_api','-v','worker_role=commit_worker'],data=(root/file).read_bytes())
 mapping=json.loads(sql("SELECT COALESCE(json_agg(json_build_object('org_id',o.org_id,'kind',m.actor_type,'old_id',m.old_id,'new_id',m.new_id)),'[]') FROM commit_private.public_id_schema_map m JOIN commit.organization_projection o USING(organization_id) WHERE m.environment_id IS NULL"))
 iam={(r['org_id'],r['kind'],r['old_id'],r['new_id']) for r in json.loads((root/'iam-preview-mapping.json').read_text())}
 assert all((r['org_id'],r['kind'],r['old_id'],r['new_id']) in iam for r in mapping)
 receipt={'status':'passed','live_database':'unchanged','image':image,'dump_sha256':hashlib.sha256(dump).hexdigest(),'mapped_actors':len(mapping),'migrations':len(actual),'receipt_fingerprint_preserved':True,'runtime_grants_verified':True,'directory':str(runroot)}
 (runroot/'verified.json').write_text(json.dumps(receipt,indent=2));print(json.dumps(receipt));passed=True
finally:
 if passed:run(['docker','rm','-f',name])
 else:print(json.dumps({'failed_isolated_container':name,'live_database':'unchanged','private_log':str(runroot/'private.log')}))
 log.close()
