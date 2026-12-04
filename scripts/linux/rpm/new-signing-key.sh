#!/usr/bin/env bash
set -euo pipefail
usage='usage: scripts/linux/rpm/new-signing-key.sh [--public FILE]... [--private FILE]

Makes the OpenPGP key that signs the .rpm and the dnf and zypper repository
metadata: one RSA 4096 primary key that only signs, with SHA-512 self-signatures
and no expiry, so rpm 4.16 (RHEL 9), rpm 6 (Fedora 43, Sequoia) and zypper all
verify it. It is made in a throwaway GNUPGHOME that is deleted afterwards.

It writes the ASCII-armored public key to every --public FILE, by default the
two committed copies, scripts/linux/rpm/ardia.asc (the one the signing script
and the install test check against) and apps/site/public/rpm/ardia.asc (served
at https://ardia.dev/rpm/ardia.asc, the gpgkey of ardia.repo). It writes the
ASCII-armored private key, with no passphrase, to --private FILE (mode 0600),
by default a new file in a new private temporary folder, and prints its path
and the key'"'"'s fingerprint. It never uploads anything or sets a secret: store
the private key as the LINUX_RPM_GPG_PRIVATE_KEY repository secret yourself,
then delete the file:

  gh secret set LINUX_RPM_GPG_PRIVATE_KEY -R ardia-browser/ardia < <private file>

It writes every public key first, keeping a copy of each file it replaces, and
the private key last: when anything fails, every public key file is put back as
it was and no private key is written. To rotate the key, write the new public
key to a scratch file and append it to both copies of ardia.asc, which keep
every key that ever signed (docs/linux-ci.md, The rpm signing key).

  --public FILE   write the public key here (repeatable; replaces the defaults)
  --private FILE  write the private key here; it must not exist yet
  -h, --help      show this help

It needs gpg (apt install gnupg, dnf install gnupg2).'

die() { echo "new-signing-key.sh: $*" >&2; exit 1; }

root=$(cd "$(dirname "$0")/../../.." && pwd -P)
publics=()
private=""
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help) echo "$usage"; exit 0 ;;
    --public) [ $# -ge 2 ] || die "--public needs a file"; publics+=("$2"); shift 2 ;;
    --private) [ $# -ge 2 ] || die "--private needs a file"; private=$2; shift 2 ;;
    *) echo "$usage" >&2; exit 64 ;;
  esac
done
[ ${#publics[@]} -gt 0 ] || publics=("$root/scripts/linux/rpm/ardia.asc" "$root/apps/site/public/rpm/ardia.asc")
command -v gpg >/dev/null || die "gpg is required (apt install gnupg, dnf install gnupg2)"
absolute() {
  [ -d "$(dirname "$1")" ] || die "no folder $(dirname "$1") for $1"
  [ -n "$(basename "$1")" ] && [ "$(basename "$1")" != . ] && [ "$(basename "$1")" != .. ] || die "$1 is not a file name"
  printf '%s/%s\n' "$(cd "$(dirname "$1")" && pwd -P)" "$(basename "$1")"
}
if [ -n "$private" ]; then
  private=$(absolute "$private")
else
  private_dir=$(mktemp -d "${TMPDIR:-/tmp}/ardia-rpm-key.XXXXXX")
  chmod 0700 "$private_dir"
  private="$private_dir/ardia-rpm-signing-key.asc"
fi
[ ! -e "$private" ] && [ ! -L "$private" ] || die "$private already exists: the private key never overwrites a file"
for index in "${!publics[@]}"; do
  publics[$index]=$(absolute "${publics[$index]}")
  [ "${publics[$index]}" != "$private" ] || die "${publics[$index]} is both the public and the private key's file"
  [ ! -d "${publics[$index]}" ] || die "${publics[$index]} is a folder"
done

home=$(mktemp -d "${TMPDIR:-/tmp}/ardia-rpm-gnupg.XXXXXX")
staged=()
placed=()
backups=()
cleanup() {
  [ ${#placed[@]} -eq 0 ] || put_back_public_keys
  gpgconf --homedir "$home" --kill all >/dev/null 2>&1 || true
  rm -rf "$home"
  [ ${#staged[@]} -eq 0 ] || rm -f "${staged[@]}"
}
put_back_public_keys() {
  local position index
  for ((position = ${#placed[@]} - 1; position >= 0; position--)); do
    index=${placed[$position]}
    if [ -n "${backups[$index]}" ]; then
      mv -f "${backups[$index]}" "${publics[$index]}" || echo "new-signing-key.sh: could not put ${publics[$index]} back; its earlier copy is ${backups[$index]}" >&2
    else
      rm -f "${publics[$index]}"
    fi
  done
  placed=()
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
chmod 0700 "$home"
printf '%s\n' 'trust-model always' 'no-auto-check-trustdb' 'cert-digest-algo SHA512' 'personal-digest-preferences SHA512 SHA384 SHA256' 'default-preference-list SHA512 SHA384 SHA256 AES256 AES192 AES ZLIB BZIP2 ZIP Uncompressed' > "$home/gpg.conf"
gpg --homedir "$home" --batch --quiet --gen-key 2>/dev/null <<'EOF' || die "gpg could not make the key"
%no-protection
Key-Type: RSA
Key-Length: 4096
Key-Usage: sign
Name-Real: Ardia
Name-Comment: rpm packages and repository
Name-Email: hello@ardia.dev
Expire-Date: 0
%commit
EOF
fingerprint=$(gpg --homedir "$home" --batch --with-colons --list-secret-keys | awk -F: '$1 == "fpr" { print $10; exit }')
[[ "$fingerprint" =~ ^[0-9A-F]{40}$ ]] || die "gpg made a key without a fingerprint"
private_staged=$(umask 077 && mktemp "$(dirname "$private")/.ardia-rpm-key.XXXXXX") || die "could not write in $(dirname "$private")"
staged+=("$private_staged")
gpg --homedir "$home" --batch --armor --export-secret-keys "$fingerprint" > "$private_staged" || die "gpg could not export the private key"
grep -q 'BEGIN PGP PRIVATE KEY BLOCK' "$private_staged" || die "gpg exported no private key"
public_staged=()
for public in "${publics[@]}"; do
  file=$(mktemp "$(dirname "$public")/.ardia-rpm-public.XXXXXX") || die "could not write in $(dirname "$public")"
  staged+=("$file")
  public_staged+=("$file")
  gpg --homedir "$home" --batch --armor --export-options export-minimal --export "$fingerprint" > "$file" || die "gpg could not export the public key"
  chmod 0644 "$file"
done
for index in "${!publics[@]}"; do
  backups[$index]=""
  if [ -e "${publics[$index]}" ]; then
    backups[$index]=$(mktemp "$(dirname "${publics[$index]}")/.ardia-rpm-public-earlier.XXXXXX") || { put_back_public_keys; die "could not keep a copy of ${publics[$index]}"; }
    staged+=("${backups[$index]}")
    cp -p "${publics[$index]}" "${backups[$index]}" || { put_back_public_keys; die "could not keep a copy of ${publics[$index]}"; }
  fi
  mv -f "${public_staged[$index]}" "${publics[$index]}" || { put_back_public_keys; die "could not write ${publics[$index]}, so every public key file is as it was and no private key was written"; }
  placed+=("$index")
done
ln "$private_staged" "$private" 2>/dev/null || { put_back_public_keys; die "$private appeared while the key was made: the private key never overwrites a file, and every public key file is as it was"; }
placed=()
echo "fingerprint $fingerprint"
printf 'public key  %s\n' "${publics[@]}"
echo "private key $private"
