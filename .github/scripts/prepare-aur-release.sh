#!/usr/bin/env bash
# Verify the release and emit package metadata only after all checks pass.
set -Eeuo pipefail
unset PYTHONOPTIMIZE  # The release guards use Python assertions.
: "${GH_REPO:?}" "${RELEASE_TAG:?}" "${GITHUB_OUTPUT:?}"
[[ $GH_REPO == ca-x/lightos-remote-desktop ]] || { echo 'Unexpected upstream repository' >&2; exit 1; }
[[ $RELEASE_TAG =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || { echo 'Expected stable vX.Y.Z tag' >&2; exit 1; }
version=${RELEASE_TAG#v}
temporary=$(mktemp -d)
trap 'rm -rf -- "$temporary"' EXIT
gh api "repos/$GH_REPO/releases/tags/$RELEASE_TAG" > "$temporary/release.json"
python3 - "$temporary/release.json" "$RELEASE_TAG" > "$temporary/archives" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
assert r['tag_name'] == sys.argv[2] and not r['draft'] and not r['prerelease'] and r['published_at'], 'Release must be published and stable'
archives = ('lightos-remoted-linux-x86_64.tar.gz',
            'lightos-remoted-windows-x86_64.zip',
            'lightos-remoted-macos-aarch64.tar.gz',
            'lightos-remoted-macos-x86_64.tar.gz')
assets = r['assets']
expected = {name for archive in archives for name in (archive, archive+'.sha256')}
assert len({a['name'] for a in assets}) == len(assets), 'Duplicate assets'
assert {a['name'] for a in assets} == expected, 'Unexpected/missing release assets'
assert all(a['state'] == 'uploaded' and a['size'] > 0 for a in assets), 'Incomplete assets'
for name in archives:
    print(name)
PY
# Resolve annotated tags through the commits API and require successful CI for
# exactly that tag/commit. A release event can arrive before CI finishes.
commit=$(gh api "repos/$GH_REPO/commits/$RELEASE_TAG" --jq .sha)
[[ $commit =~ ^[0-9a-f]{40}$ ]]
ready=false
for _attempt in {1..60}; do
    gh api --method GET "repos/$GH_REPO/actions/workflows/ci.yml/runs" -f head_sha="$commit" -f event=push -f per_page=100 > "$temporary/runs.json"
    if python3 - "$temporary/runs.json" "$RELEASE_TAG" "$commit" <<'PY'
import json, sys
runs = [r for r in json.load(open(sys.argv[1]))['workflow_runs'] if r['head_branch'] == sys.argv[2] and r['head_sha'] == sys.argv[3]]
assert runs, 'No CI run for release tag'
latest = max(runs, key=lambda r: r['run_number'])
assert latest['status'] == 'completed' and latest['conclusion'] == 'success', 'Release CI is not successful'
PY
    then ready=true; break; fi
    sleep 15
done
[[ $ready == true ]] || { echo 'Release tag CI did not pass' >&2; exit 1; }
# Preserve tracked pkgrel on retries. Force never permits a downgrade.
curl --globoff --fail --silent --show-error --location --retry 3 --retry-all-errors --connect-timeout 15 --max-time 120 \
    'https://aur.archlinux.org/rpc/v5/info?arg[]=lightos-remoted-bin' > "$temporary/aur.json"
python3 - "$temporary/aur.json" "$version" "${FORCE_RELEASE:-false}" > "$temporary/decision" <<'PYTHON'
import json, re, sys
from pathlib import Path
name = 'lightos-remoted-bin'
wanted = tuple(map(int, sys.argv[2].split('.')))
assert sys.argv[3] in ('true', 'false'), 'Invalid force input'
r = json.load(open(sys.argv[1]))
assert r['type'] == 'multiinfo' and r['resultcount'] == len(r['results']) <= 1, 'Invalid AUR response'
text = Path(name, 'PKGBUILD').read_text()
tracked = re.search(r'^pkgver=(\d+\.\d+\.\d+)$', text, re.M)
rel = re.search(r'^pkgrel=([1-9]\d*)$', text, re.M)
assert tracked and rel, 'Unrecognized tracked package version'
tracked_version = tuple(map(int, tracked[1].split('.')))
assert wanted >= tracked_version, 'Refusing downgrade from tracked version'
pkgrel = int(rel[1]) if wanted == tracked_version else 1
same = False
if r['results']:
    package = r['results'][0]
    assert package['Name'] == name, 'Unexpected AUR package'
    match = re.fullmatch(r'(\d+)\.(\d+)\.(\d+)-([1-9]\d*)', package['Version'])
    assert match, 'Unrecognized AUR version'
    published = tuple(map(int, match.groups()[:3]))
    assert wanted >= published, 'Refusing AUR downgrade'
    if wanted == published:
        assert pkgrel >= int(match[4]), 'Refusing pkgrel downgrade'
        same = pkgrel == int(match[4])
print('publish=' + str(not same or sys.argv[3] == 'true').lower())
print('pkgrel=' + str(pkgrel))
print('version=' + sys.argv[2])
PYTHON
# Bind every checksum to the expected filename, including the Windows ZIP.
gh release download "$RELEASE_TAG" --repo "$GH_REPO" --pattern 'lightos-remoted-*' --dir "$temporary"
python3 - "$temporary" <<'PYTHON'
import hashlib, shutil, sys, tarfile
from pathlib import Path, PurePosixPath
root = Path(sys.argv[1])
for name in (root / 'archives').read_text().splitlines():
    with (root / name).open('rb') as stream:
        digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    assert (root / (name + '.sha256')).read_text().strip() == f'{digest}  {name}', f'Invalid checksum for {name}'

# Only copy the expected Linux executable and license, never archive links or arbitrary paths.
bundle = 'lightos-remoted-linux-x86_64'
with tarfile.open(root / (bundle + '.tar.gz')) as archive:
    required = {bundle + '/lightos-remoted', bundle + '/LICENSE'}
    seen = set()
    for member in archive:
        path = PurePosixPath(member.name)
        assert not path.is_absolute() and '..' not in path.parts and path.parts[0] == bundle, 'Unexpected archive path'
        assert member.isdir() or member.isfile(), 'Unexpected archive link/device'
        assert path not in seen, 'Duplicate archive member'
        seen.add(path)
        if member.name in required:
            assert member.isfile() and member.size > 0, 'Empty or invalid payload'
            with archive.extractfile(member) as source, (root / path.name).open('xb') as output:
                shutil.copyfileobj(source, output)
            required.remove(member.name)
    assert not required, f'Missing Linux payload: {required}'
PYTHON
readelf -h "$temporary/lightos-remoted" | grep -Fq 'Advanced Micro Devices X86-64'
readelf -d "$temporary/lightos-remoted" > "$temporary/dynamic"
if grep -Eq 'NEEDED.*\[[^]]*/' "$temporary/dynamic"; then
    echo 'Unexpected path in Linux shared library dependency' >&2
    exit 1
fi
cat "$temporary/decision" >> "$GITHUB_OUTPUT"
