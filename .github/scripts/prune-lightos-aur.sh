#!/usr/bin/env bash
set -euo pipefail
[[ ${1:-lightos-remoted-bin} == lightos-remoted-bin ]] || { echo 'Unknown AUR package' >&2; exit 1; }
assets=(lightos-remoted-bin.install aquamarine-wayland.patch)
# Only exact package assets and action-generated metadata survive deployment.
shopt -s dotglob nullglob
for file in *; do
    [[ -e $file || -L $file ]] || continue
    keep=false
    for allowed in .git .SRCINFO PKGBUILD "${assets[@]}"; do
        [[ $file != "$allowed" ]] || keep=true
    done
    if [[ $keep == false ]]; then rm -rf -- "$file"; fi
done
for file in PKGBUILD .SRCINFO "${assets[@]}"; do
    [[ -s $file && -f $file && ! -L $file ]] || exit 1
done
if grep -Eq "['\"]SKIP['\"]" PKGBUILD; then
    exit 1
else
    [[ $? == 1 ]] # A read error is not a clean checksum check.
fi
