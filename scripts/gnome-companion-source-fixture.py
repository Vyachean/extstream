#!/usr/bin/env python3
# Test fixture for the source-action CLI used by test-gnome-registered.sh and the
# local GTK harness. It records every call (argv, stdin, stdout, exit code) and reads
# a scenario word from $HOME/extstream-companion-source-scenario so tests can force
# each refusal path: ok, identity-refused, misidentified-result, malformed-result,
# uncertain-exit, slow-apply. Rows live in $HOME/extstream-companion-fixture-populated.json.
import hashlib
import json
import os
import pathlib
import sys
import time

home = pathlib.Path(os.environ['HOME'])
rows_path = home / 'extstream-companion-fixture-populated.json'
scenario_path = home / 'extstream-companion-source-scenario'
calls_path = home / 'extstream-companion-source-calls.jsonl'


def emit(code, stdout, stderr, record):
    entry = dict(record, stdout=stdout, code=code)
    with calls_path.open('a') as handle:
        handle.write(json.dumps(entry, sort_keys=True) + '\n')
    sys.stdout.write(stdout)
    sys.stderr.write(stderr)
    raise SystemExit(code)


args = sys.argv[1:]
if args == ['sources', '--json']:
    scenario = scenario_path.read_text().strip() if scenario_path.exists() else 'ok'
    if scenario == 'delayed-sources':
        reached_path = home / 'extstream-companion-delayed-sources-reached'
        release_path = home / 'extstream-companion-delayed-sources-release'
        reached_path.write_text('reached\n')
        deadline = time.monotonic() + 20
        while not release_path.exists():
            if time.monotonic() >= deadline:
                raise SystemExit('timed out waiting to release delayed sources response')
            time.sleep(0.02)
    sys.stdout.write(rows_path.read_text())
    raise SystemExit(0)
if len(args) != 4 or args[0] != 'source-action' or args[3] not in ('--preview-json', '--apply-json'):
    raise SystemExit(9)
_, uuid, action, flag = args
stdin = sys.stdin.read() if flag == '--apply-json' else ''
record = {'argv': args, 'stdin': stdin}
scenario = scenario_path.read_text().strip() if scenario_path.exists() else 'ok'
data = json.loads(rows_path.read_text())
rows = data['sources']
row = next((item for item in rows if item['uuid'] == uuid), None)
if row is None or action not in ('notify', 'auto', 'remove'):
    emit(7, '', 'Source is not tracked; review the action again.\n', record)


def binding(item):
    return 'sha256:' + hashlib.sha256(json.dumps(item, sort_keys=True).encode()).hexdigest()


# Mirror src/companion.rs action_preview: flags, restrictions and warnings derive from the same state.
verified = row['state'] == 'installed'
pending = row['state'] == 'pending'
has_previous = bool(row.get('has_previous', False))
restrictions = []
if action == 'auto' and pending:
    restrictions.append('pending delivery blocks automatic mode')
if action == 'auto' and not verified:
    restrictions.append('automatic mode requires a verified installed baseline')
if action == 'remove' and pending:
    restrictions.append('pending delivery blocks source removal')
if action == 'remove' and has_previous:
    restrictions.append('recorded previous tree blocks source removal')
if action == 'auto':
    warning = 'Future compatible verified stable updates may be delivered without prompts. Extensions run user code. GNOME delivery is nontransactional and creates no new rollback backup.'
elif action == 'remove':
    warning = 'Removing this source stops tracking and keeps installed extension files. Revoking automatic permission affects future updates only.'
else:
    warning = ''
preview = {
    'format': 'extstream-companion-source-action-preview', 'version': 1, 'uuid': uuid, 'action': action,
    'repository_url': row['url'], 'repository_id': '123', 'owner_id': '456',
    'release_tag': '<v1>&', 'release_id': '791', 'asset_id': '792',
    'digest': 'sha256:' + 'a' * 64, 'current_mode': row['mode'],
    'verified_baseline': verified, 'pending': pending,
    'has_previous': has_previous, 'restrictions': restrictions, 'warning': warning,
    'state_binding': binding(row),
}
if flag == '--preview-json':
    emit(0, json.dumps(preview, separators=(',', ':')) + '\n', '', record)

# Apply must receive exactly the reviewed preview for the current source state.
if json.loads(stdin) != preview:
    emit(8, '', 'Source state changed; review the action again.\n', record)
if scenario == 'identity-refused':
    emit(8, '', 'fixture changed identity refusal\n', record)
if restrictions:
    emit(8, '', 'Source action is restricted.\n', record)
if scenario == 'slow-apply':
    time.sleep(2)
if action == 'remove':
    data['sources'] = [item for item in rows if item['uuid'] != uuid]
else:
    row['mode'] = action
rows_path.write_text(json.dumps(data, separators=(',', ':')) + '\n')
if scenario == 'uncertain-exit':
    emit(1, '', '', record)
if scenario == 'malformed-result':
    emit(0, '{not-json\n', '', record)
result_uuid = 'other@example.org' if scenario == 'misidentified-result' else uuid
result = {'format': 'extstream-companion-source-action-result', 'version': 1, 'uuid': result_uuid, 'action': action}
emit(0, json.dumps(result, separators=(',', ':')) + '\n', '', record)
