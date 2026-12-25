#!/bin/bash
# Execute only after the parent IAM/catalog gate and configuration recovery checks.
set -Eeuo pipefail
umask 077
bootstrap=${1:?reviewed staged bootstrap.py}
secret_arn=${2:?existing runtime secret ARN}
database_host=${3:?existing production database hostname}
python3 - "$secret_arn" "$database_host" <<'PYRECOVERY'
import hashlib,json,pathlib,subprocess,sys
r=json.loads(pathlib.Path('/var/backups/silicon-iam5/commit-recovery.json').read_text())
assert r['bootstrap_lifecycle_callback_configured'] is False
assert sys.argv[1]==r['secrets'][0]['arn'] and sys.argv[2]==r['database_endpoint']
assert r['service']=='commit' and r['status']=='ready' and r['quiesced'] is True
assert r['rds_snapshot']['status']=='available' and r['rds_snapshot']['encrypted']
assert r['host_snapshots'] and all(s['status']=='completed' and s['encrypted'] for s in r['host_snapshots'])
assert all(hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()==h for p,h in r['before']['config_hashes'].items())
for secret in r['secrets']:
 if not secret['used_at_install']:continue
 current=json.loads(subprocess.check_output(['aws','secretsmanager','get-secret-value','--region','us-east-1','--secret-id',secret['arn'],'--query','{VersionId:VersionId,VersionStages:VersionStages}','--output','json']))
 assert current['VersionId']==secret['version_id'] and secret['pinned_stage'] in current['VersionStages'] and 'AWSCURRENT' in current['VersionStages']
PYRECOVERY
image='234951665042.dkr.ecr.us-east-1.amazonaws.com/silicon-commit@sha256:72dda42f258f26bb9a1a1d4896b0c52739171386cf73d1142180fe2e21af0b64'
printf '%s  %s\n' 0bcb8ac4eab5c9b66c51bddd24b0f463f8cc455c8eec34a3790e6df5c51b4304 "$bootstrap" | sha256sum --check --status
for name in commit-api commit-worker; do
  [ "$(docker inspect --format '{{.State.Running}}' "$name")" = false ]
done
on_exit() {
  result=$?
  trap - EXIT
  if [ "$result" -ne 0 ]; then docker stop --time 45 commit-worker commit-api >/dev/null 2>&1 || true; fi
  exit "$result"
}
trap on_exit EXIT
python3 "$bootstrap" "$secret_arn" "$database_host" "$image"
for name in commit-api commit-worker; do
  [ "$(docker inspect --format '{{.Config.Image}}' "$name")" = "$image" ]
  [ "$(docker inspect --format '{{.State.Running}}' "$name")" = true ]
done
for attempt in $(seq 1 45); do
  if curl --fail --silent --max-time 3 http://127.0.0.1:8080/readyz >/dev/null; then exit 0; fi
  sleep 2
done
exit 1
