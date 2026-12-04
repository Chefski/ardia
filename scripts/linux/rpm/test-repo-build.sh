#!/usr/bin/env bash
set -euo pipefail
usage='usage: scripts/linux/rpm/test-repo-build.sh <new .rpm> <older .rpm> <out dir>

Builds what scripts/linux/rpm-install-test.sh serves, the way the release signs
it: two throwaway signing keys (new-signing-key.sh), the older and the new .rpm
signed with the first (sign-release.sh), and three versions of the repository
for the new one, each with its latest file naming the release it sits on:
  good      the new .rpm and its signed metadata
  tampered  the same, with a repomd.xml changed after it was signed
  foreign   the new .rpm signed with the second key, under metadata signed with
            the first
It needs gpg, rpm, rpmsign and createrepo_c (it runs in ubuntu:24.04, as the
Release workflow'"'"'s linux-rpm-sign job does).'

case "${1:-}" in -h|--help) echo "$usage"; exit 0 ;; esac
[ $# -eq 3 ] || { echo "$usage" >&2; exit 64; }
die() { echo "test-repo-build.sh: $*" >&2; exit 1; }
here=$(cd "$(dirname "$0")" && pwd -P)
new_rpm=$1
older_rpm=$2
out=$3
version_of() {
  local version
  version=$(rpm -qp --qf '%{VERSION}' "$1" 2>/dev/null) || die "$1 doesn't read as an rpm"
  echo "${version/\~/-}"
}
new=$(version_of "$new_rpm")
older=$(version_of "$older_rpm")
mkdir -p "$out/keys"
"$here/new-signing-key.sh" --public "$out/ardia.asc" --private "$out/keys/ardia.key" >/dev/null
"$here/new-signing-key.sh" --public "$out/keys/foreign.asc" --private "$out/keys/foreign.key" >/dev/null
cp "$here/ardia.repo" "$here/ardia-zypper.repo" "$out/"

sign() {
  local folder=$1 version=$2 source=$3
  shift 3
  mkdir -p "$folder"
  cp "$source" "$folder/Ardia-$version-linux-x64.rpm"
  "$here/sign-release.sh" --dir "$folder" "$@" >/dev/null
}
sign "$out/older" "$older" "$older_rpm" --key "$out/keys/ardia.key" --public-key "$out/ardia.asc"
find "$out/older" -name 'ardia-rpm-repodata-*' -delete
sign "$out/good/v$new" "$new" "$new_rpm" --key "$out/keys/ardia.key" --public-key "$out/ardia.asc"
mkdir -p "$out/tampered"
cp -al "$out/good/v$new" "$out/tampered/v$new"
repomd="$out/tampered/v$new/ardia-rpm-repodata-repomd.xml"
rm "$repomd"
sed 's|<revision>|<revision>0|' "$out/good/v$new/ardia-rpm-repodata-repomd.xml" > "$repomd"
! cmp -s "$repomd" "$out/good/v$new/ardia-rpm-repodata-repomd.xml" || die "the tampered repomd.xml is unchanged"
sign "$out/foreign/v$new" "$new" "$new_rpm" --key "$out/keys/foreign.key" --public-key "$out/keys/foreign.asc"
"$here/sign-release.sh" --dir "$out/foreign/v$new" --key "$out/keys/ardia.key" --public-key "$out/ardia.asc" --repo-only >/dev/null
for scenario in good tampered foreign; do echo "$new" > "$out/$scenario/latest"; done
echo "signed $older and $new; repositories: good tampered foreign"
