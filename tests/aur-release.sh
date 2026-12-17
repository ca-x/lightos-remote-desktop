#!/usr/bin/env bash
# Exercise release publication guards with isolated API/download fixtures.
set -Eeuo pipefail
repository=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
temporary=$(mktemp -d)
trap 'rm -rf -- "$temporary"' EXIT
mkdir -p "$temporary/bin" "$temporary/lightos-remoted-bin"
export AUR_RELEASE_FIXTURE=$temporary
export GH_REPO=ca-x/lightos-remote-desktop RELEASE_TAG=v0.1.26 GITHUB_OUTPUT=$temporary/output FORCE_RELEASE=false
cat > "$temporary/bin/gh" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
case $1 in
api)
    if [[ $2 == --method ]]; then shift 2; fi
    case $2 in
    */releases/tags/*) cat "$AUR_RELEASE_FIXTURE/release.json" ;;
    */commits/*) printf '%040d\n' 1 ;;
    */actions/workflows/*) cat "$AUR_RELEASE_FIXTURE/runs.json" ;;
    *) exit 2 ;;
    esac ;;
release)
    [[ $2 == download && $6 == --pattern && $7 == 'lightos-remoted-*' && $8 == --dir ]]
    cp "$AUR_RELEASE_FIXTURE"/lightos-remoted-*.* "$9/" ;;
*) exit 3 ;;
esac
MOCK
cat > "$temporary/bin/curl" <<'MOCK'
#!/usr/bin/env bash
[[ ${!#} == 'https://aur.archlinux.org/rpc/v5/info?arg[]=lightos-remoted-bin' ]] || exit 2
cat "$AUR_RELEASE_FIXTURE/aur.json"
MOCK
# Tests do not wait for a failing workflow to change state.
printf '#!/bin/sh\nexit 1\n' > "$temporary/bin/sleep"
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
    # The real readelf inspects /usr/bin/true on the x86_64 Linux CI runner.
    cat > "$temporary/bin/readelf" <<'MOCK'
#!/usr/bin/env bash
[[ -s $2 ]] || exit 2
case $1 in
    -h) echo 'Advanced Micro Devices X86-64' ;;
    -d) echo 'Dynamic section' ;;
    *) exit 2 ;;
esac
MOCK
fi
chmod +x "$temporary/bin/"*
export PATH=$temporary/bin:$PATH
export COPYFILE_DISABLE=1
bundle=lightos-remoted-linux-x86_64
mkdir -p "$temporary/archive/$bundle"
cp /usr/bin/true "$temporary/archive/$bundle/lightos-remoted"
printf 'fixture license\n' > "$temporary/archive/$bundle/LICENSE"
repack() { tar -C "$temporary/archive" -czf "$temporary/$bundle.tar.gz" "$bundle"; }
repack
reset() {
    # Keep fixture versions independent of the tracked release.
    sed 's/^pkgver=.*/pkgver=0.1.26/; s/^pkgrel=.*/pkgrel=1/' "$repository/lightos-remoted-bin/PKGBUILD" > "$temporary/lightos-remoted-bin/PKGBUILD"
    python3 - <<'PY'
import hashlib, json, os
from pathlib import Path
p = Path(os.environ['AUR_RELEASE_FIXTURE'])
assets = []
for name in ('lightos-remoted-linux-x86_64.tar.gz', 'lightos-remoted-windows-x86_64.zip',
             'lightos-remoted-macos-aarch64.tar.gz', 'lightos-remoted-macos-x86_64.tar.gz'):
    if not (p / name).exists():
        (p / name).write_text(name)
    digest = hashlib.sha256((p / name).read_bytes()).hexdigest()
    (p / (name + '.sha256')).write_text(f'{digest}  {name}\n')
    assets.extend(dict(name=file, state='uploaded', size=(p / file).stat().st_size)
                  for file in (name, name + '.sha256'))
(p/'release.json').write_text(json.dumps(dict(tag_name='v0.1.26', draft=False, prerelease=False, published_at='2026-12-17', assets=assets)))
(p/'runs.json').write_text(json.dumps(dict(workflow_runs=[dict(head_branch='v0.1.26',head_sha=f'{1:040}',status='completed',conclusion='success',run_number=100)])))
(p/'aur.json').write_text(json.dumps(dict(type='multiinfo',resultcount=0,results=[])))
(p/'output').write_text('')
PY
    RELEASE_TAG=v0.1.26
    GH_REPO=ca-x/lightos-remote-desktop
    FORCE_RELEASE=false
}
mutate() {
    python3 - "$1" "$2" <<'PY'
import json, os, sys
from pathlib import Path
p=Path(os.environ['AUR_RELEASE_FIXTURE'])/sys.argv[1]
r=json.loads(p.read_text())
exec(sys.argv[2])
p.write_text(json.dumps(r))
PY
}
run() { (cd "$temporary" && bash "$repository/.github/scripts/prepare-aur-release.sh") > "$temporary/log" 2>&1; }
reject() {
    if run || [[ -s $GITHUB_OUTPUT ]]; then echo "FAIL: $1 accepted or produced output" >&2; exit 1; fi
    checks=$((checks+1))
}
checks=0
reset
run
grep -q '^publish=true$' "$GITHUB_OUTPUT"
checks=$((checks+1))
for property in draft prerelease; do
    reset
    mutate release.json "r['$property']=True"
    reject "$property"
done
reset
mutate release.json "r['assets'].append(dict(name='unexpected',state='uploaded',size=123))"
reject 'unexpected asset'
reset
mutate release.json "r['assets'].pop()"
reject 'missing asset'
reset
mutate release.json "r['assets'].append(r['assets'][0])"
reject 'duplicate asset'
reset
mutate release.json "r['assets'][1]['size']=0"
reject 'empty checksum'
reset
mutate release.json "r['assets'][3]['state']='new'"
reject 'unfinished upload'
reset
mutate release.json "r['assets'] = r['assets'][:2]"
reject 'missing native platforms'
reset
mutate release.json "r['tag_name']='v0.1.27'"
reject 'mismatched release tag'
reset
RELEASE_TAG='v0.1.26;echo INJECTION'
reject 'malformed tag'
reset
GH_REPO=someone/else
reject 'unexpected repository'
reset
mutate runs.json "r['workflow_runs'][0]['conclusion']='failure'"
reject 'failed tag CI'
reset
mutate runs.json "r['workflow_runs'][0]['head_sha']='a'*40"
reject 'different commit CI'
reset
mutate runs.json "r['workflow_runs'][0]['head_branch']='main'"
reject 'branch CI on the same commit'
reset
mutate runs.json "r['workflow_runs'].append(dict(r['workflow_runs'][0],run_number=101,conclusion='failure'))"
reject 'older successful run followed by failure'
reset
mutate aur.json "r.update(resultcount=1,results=[dict(Name='lightos-remoted-bin',Version='0.2.0-1')])"
reject 'AUR downgrade'
reset
mutate aur.json "r.update(resultcount=1,results=[dict(Name='lightos-remoted-bin',Version='0.1.26-2')])"
reject 'pkgrel downgrade'
reset
mutate aur.json "r.update(resultcount=1,results=[dict(Name='lightos-remoted-bin',Version='0.1.26-1')])"
run
grep -q '^publish=false$' "$GITHUB_OUTPUT"
checks=$((checks+1))
FORCE_RELEASE=true
: > "$GITHUB_OUTPUT"
run
grep -q '^publish=true$' "$GITHUB_OUTPUT"
checks=$((checks+1))
for archive in "$bundle.tar.gz" lightos-remoted-windows-x86_64.zip lightos-remoted-macos-{aarch64,x86_64}.tar.gz; do
    reset
    printf 'invalid checksum\n' > "$temporary/$archive.sha256"
    reject "invalid checksum for $archive"
done
reset
cp "$temporary/$bundle.tar.gz.sha256" "$temporary/lightos-remoted-windows-x86_64.zip.sha256"
reject 'checksum for a different artifact'
ln -s LICENSE "$temporary/archive/$bundle/link"
repack
reset
reject 'link in Linux archive'
rm "$temporary/archive/$bundle/link"
repack
reset
sed 's/^pkgver=.*/pkgver=0.1.26/; s/^pkgrel=.*/pkgrel=2/' "$repository/lightos-remoted-bin/PKGBUILD" > "$temporary/lightos-remoted-bin/PKGBUILD"
mutate aur.json "r.update(resultcount=1,results=[dict(Name='lightos-remoted-bin',Version='0.1.26-1')])"
run
grep -q '^pkgrel=2$' "$GITHUB_OUTPUT"
grep -q '^publish=true$' "$GITHUB_OUTPUT"
checks=$((checks+1))
reset
FORCE_RELEASE=true
mutate aur.json "r.update(resultcount=1,results=[dict(Name='lightos-remoted-bin',Version='0.1.26-2')])"
reject 'forced pkgrel downgrade'
reset
sed 's/^pkgver=.*/pkgver=0.1.25/; s/^pkgrel=.*/pkgrel=4/' "$repository/lightos-remoted-bin/PKGBUILD" > "$temporary/lightos-remoted-bin/PKGBUILD"
run
grep -q '^version=0.1.26$' "$GITHUB_OUTPUT"
grep -q '^pkgrel=1$' "$GITHUB_OUTPUT"
checks=$((checks+1))
reset
sed 's/^pkgver=.*/pkgver=0.1.27/' "$repository/lightos-remoted-bin/PKGBUILD" > "$temporary/lightos-remoted-bin/PKGBUILD"
reject 'downgrade from tracked package'
reset
mutate aur.json "r.update(resultcount=2,results=[dict(Name='lightos-remoted-bin',Version='0.1.26-1')]*2)"
reject 'duplicate AUR package'
reset
mutate aur.json "r.update(resultcount=1,results=[dict(Name='unexpected',Version='0.1.26-1')])"
reject 'unexpected AUR package'
reset
mutate aur.json "r.update(resultcount=1)"
reject 'inconsistent AUR count'
# The deploy action runs pruning after real checksums and .SRCINFO generation.
prune_fixture=$temporary/prune
reset_prune() {
    local file
    rm -rf -- "$prune_fixture"
    mkdir -p "$prune_fixture/.git" "$prune_fixture/src" "$prune_fixture/pkg"
    printf "sha256sums=('abc123')\n" > "$prune_fixture/PKGBUILD"
    for file in .SRCINFO lightos-remoted-bin.install aquamarine-wayland.patch; do
        printf 'fixture\n' > "$prune_fixture/$file"
    done
    for file in bootstrap.sh activation.sh lightos-remote-desktop.service lightos-remote-desktop-session.service download.tar.gz upstream.env .state.json ..old; do
        printf 'obsolete fixture\n' > "$prune_fixture/$file"
    done
    ln -s /nonexistent "$prune_fixture/dangling-download"
}
prune() { (cd "$prune_fixture" && bash "$repository/.github/scripts/prune-lightos-aur.sh"); }
reject_prune() { if prune; then echo "FAIL: pruning accepted $1" >&2; exit 1; fi; checks=$((checks+1)); }
reset_prune
prune
printf '%s\n' .SRCINFO .git PKGBUILD aquamarine-wayland.patch lightos-remoted-bin.install > "$temporary/expected-allowlist"
(cd "$prune_fixture" && LC_ALL=C ls -1A) > "$temporary/actual-allowlist"
cmp "$temporary/expected-allowlist" "$temporary/actual-allowlist"
checks=$((checks+1))
for file in PKGBUILD .SRCINFO lightos-remoted-bin.install aquamarine-wayland.patch; do
    reset_prune
    rm -- "$prune_fixture/$file"
    reject_prune "missing $file"
    reset_prune
    rm -- "$prune_fixture/$file"
    ln -s "$temporary/lightos-remoted-bin/PKGBUILD" "$prune_fixture/$file"
    reject_prune "symlink $file"
done
reset_prune
printf "sha256sums=('SKIP')\n" > "$prune_fixture/PKGBUILD"
reject_prune 'unresolved checksum'
if (cd "$prune_fixture" && bash "$repository/.github/scripts/prune-lightos-aur.sh" unknown); then echo 'Unknown package accepted' >&2; exit 1; fi
checks=$((checks+1))
printf 'AUR release guards: %s checks passed (fixture APIs; no external publication).\n' "$checks"
