#!/usr/bin/env bash
set -euo pipefail

usage="usage: publish.sh <version> [--dry-run] [--break-lock]"
version="${1:?$usage}"
shift
dry=0
break_lock=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry=1 ;;
    --break-lock) break_lock=1 ;;
    *) echo "error: unknown option $arg ($usage)" >&2; exit 1 ;;
  esac
done
here="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$here" rev-parse --show-toplevel)"
. "$root/scripts/lib/releases.sh"
dist="${RELEASE_DIST:-$root/dist/$version}"
die() { echo "error: $*" >&2; exit 1; }
run() {
  echo "+ $*"
  [ "$dry" = 1 ] || "$@"
}

channel="$(channel_of "$version")"
dmg="$dist/Ardia-$version.dmg"
zip="$dist/Ardia-$version.zip"
feed="$dist/appcast.xml"

assets=()
for file in "$dmg" "$zip" "$feed"; do
  [ -f "$file" ] || die "no $file (scripts/release.sh $version first)"
  assets+=("$file")
done
app_symbols="$dist/$(app_symbols_name "$version")"
app_uuids="$dist/$(app_uuids_name "$version")"
for file in "$app_symbols" "$app_uuids"; do
  [ -f "$file" ] && [ -s "$file" ] || die "no $file: a release ships the app's symbols, or its crashes can't be named (scripts/release.sh packs them; in CI the sign job's release artifact carries them)"
  assets+=("$file")
done
echo "PASS  the app's symbols join the release"
built="$dist/appcast.built.xml"
[ -f "$built" ] || cp "$feed" "$built"
delta_lines="$(appcast deltas "$built" "$version")" || die "couldn't read $version's deltas from $built"
deltas=0
while read -r from url length signature; do
  [ -n "$from" ] || continue
  name="${url##*/}"
  delta="$dist/$name"
  [ "$url" = "$REPO_URL/releases/download/v$version/$name" ] || die "$version's delta from build $from points at $url, not at v$version's release"
  [ -f "$delta" ] || die "no $delta: the appcast lists it (in CI the sign job's release artifact carries the .delta files)"
  [ "$length" = "$(stat -f %z "$delta")" ] || die "the appcast's length for $name is $length, the file is $(stat -f %z "$delta")"
  assets+=("$delta")
  deltas=$((deltas + 1))
done <<<"$delta_lines"
echo "PASS  $deltas Sparkle delta(s) join the release"
"$root/scripts/release/check-packages.sh" "$dist" "$version" || die "the update zip or the DMG isn't laid out as installs expect (scripts/release/check-packages.sh)"
linux="$dist/linux"
new_repodata=()
if [ -d "$linux" ]; then
  linux_assets="$("$root/scripts/linux/release-assets.sh" "$linux" "$version")" \
    || die "the Linux build in $linux can't ship as $version (above)"
  while IFS= read -r asset; do
    [ -n "$asset" ] || continue
    assets+=("$asset")
    case "${asset##*/}" in ardia-rpm-repodata-*) new_repodata+=("$asset") ;; esac
  done <<<"$linux_assets"
  echo "PASS  the Linux assets join the release"
  [ ${#new_repodata[@]} -eq 0 ] || echo "PASS  the dnf and zypper repository of the signed .rpm joins the release"
  linux_update="$linux/Ardia-$version-linux-update.txt"
  if [ -f "$linux_update" ] && [ -f "$linux_update.sig" ]; then
    assets+=("$linux_update" "$linux_update.sig")
    echo "PASS  the signed Linux self-update manifest joins the release"
  else
    echo "note: no signed $(basename "$linux_update") in $linux: installed Linux apps won't update themselves to $version"
  fi
else
  echo "note: no $linux: the release ships without the Linux tarball"
fi
windows="$dist/windows"
if [ -d "$windows" ]; then
  windows_assets=()
  for cpu in x64 arm64; do
    windows_setup="Ardia-$version-windows-$cpu-setup.exe"
    for file in "$windows/$windows_setup" "$windows/$windows_setup.sha256"; do
      [ -f "$file" ] || die "$windows has no $(basename "$file") (the Release workflow's windows job makes them, or remove $windows to publish without Windows)"
    done
    windows_assets+=("$windows_setup")
  done
  windows_source="Ardia-$version-windows-source.tar.xz"
  for file in "$windows/$windows_source" "$windows/$windows_source.sha256"; do
    [ -f "$file" ] || die "$windows has no $(basename "$file"): the installers ship only beside their engine's source"
  done
  windows_assets+=("$windows_source")
  stamped_version="$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["version"])' "$windows/Ardia.build.json" 2>/dev/null)" \
    || die "$windows has no readable Ardia.build.json"
  [ "$stamped_version" = "$version" ] || die "the Windows installers in $windows are Ardia $stamped_version, not $version"
  (cd "$windows" && for file in "${windows_assets[@]}"; do shasum -a 256 -c --quiet "$file.sha256" || exit 1; done) \
    || die "the Windows files in $windows don't match their .sha256 files"
  for file in "${windows_assets[@]}"; do assets+=("$windows/$file" "$windows/$file.sha256"); done
  echo "PASS  the Windows installers and their engine's source join the release"
else
  echo "note: no $windows: the release ships without the Windows installers"
fi
item_channel="$(appcast channel "$built" "$version")"
[ "$item_channel" = "$channel" ] || die "$version's item in $feed is on the $item_channel channel, not $channel"
[ -f "$dist/release-notes.md" ] || die "no $dist/release-notes.md"
if ! git -C "$root" ls-remote --exit-code --tags origin "refs/tags/v$version" >/dev/null 2>&1; then
  [ "$dry" = 1 ] && echo "note: v$version isn't on origin yet (git tag v$version && git push origin main v$version)" \
    || die "push the tag first: git tag v$version && git push origin main v$version"
fi
. "$here/publish-lock.sh"

work="$(mktemp -d "${TMPDIR:-/tmp}/ac-publish.XXXXXX")"
trap 'release_lock; rm -rf "$work"' EXIT
trap 'exit 130' INT TERM HUP
take_lock "$version" "$dry" "$break_lock"
stable_tag="$(latest_stable_tag)"
if [ "$channel" = stable ]; then
  previous_repodata="$("$root/scripts/linux/rpm/previous-repodata.sh" --repo "$REPO" --tag "$stable_tag" --scratch "$work" ${new_repodata[@]+"${new_repodata[@]}"})" \
    || die "scripts/linux/rpm/previous-repodata.sh couldn't run (above)"
  while IFS= read -r asset; do
    [ -n "$asset" ] && assets+=("$asset")
  done <<<"$previous_repodata"
fi

merged="$feed"
[ "$dry" = 1 ] && merged="$work/appcast.xml"
if download_live_feed "$stable_tag" "$work/live" && node "$root/scripts/release/feed-check.mjs" "$work/live/appcast.xml" "$version"; then
  appcast merge "$work/live/appcast.xml" "$built" "$version" "$merged"
elif [ "${PUBLISH_NEW_FEED:-0}" = 1 ] || [ "$dry" = 1 ]; then
  echo "note: $stable_tag has no usable appcast.xml: $version starts the feed"
  cp "$built" "$merged"
else
  die "$stable_tag has no usable appcast.xml (missing, empty or not a whole Sparkle appcast), so publishing would start a feed without every earlier release: put the last good one back (.agents/guides/releasing-reference.md › Feed recovery), or set PUBLISH_NEW_FEED=1 if $version really starts the feed"
fi
appcast check-above "$merged" "$version"
if [ "$channel" = stable ]; then
  latest_version="${stable_tag#v}"
  [ "$version" != "$latest_version" ] && [ "$(printf '%s\n%s\n' "$latest_version" "$version" | sort -V | tail -1)" = "$version" ] \
    || die "$version isn't above the latest stable release ($latest_version): publishing it as latest would move every download and feed backward"
  echo "PASS  $version is above the latest stable release ($latest_version)"
fi

if [ "$channel" = nightly ]; then
  release_flags=(--prerelease --latest=false)
else
  release_flags=(--latest)
fi
run gh release create "v$version" -R "$REPO" "${release_flags[@]}" --verify-tag --title "Ardia $version" \
  --notes-file "$dist/release-notes.md" "${assets[@]}"
if [ "$channel" = nightly ]; then
  nightly_notes="The newest nightly, always as Ardia-Nightly.dmg (https://ardia.dev/nightly). Now $version: its notes and source are at $REPO_URL/releases/tag/v$version. Every nightly's notes: $RELEASE_NOTES_URL"
  if ! gh release view nightly -R "$REPO" >/dev/null 2>&1; then
    run gh release create nightly -R "$REPO" --prerelease --latest=false --title "Ardia Nightly" --notes "$nightly_notes"
  fi
  cp -c "$dmg" "$work/Ardia-Nightly.dmg"
  run gh release upload nightly -R "$REPO" --clobber "$work/Ardia-Nightly.dmg"
  run gh release edit nightly -R "$REPO" --notes "$nightly_notes"
  run gh release upload "$stable_tag" -R "$REPO" --clobber "$merged"
fi

tap() { [ "${PUBLISH_TAP:-1}" = 0 ] && { echo "note: the Homebrew tap is left alone (PUBLISH_TAP=0): run update-tap.sh $version"; return 0; }; "$here/update-tap.sh" "$@"; }
[ "$dry" = 1 ] && { tap "$version" --dry-run || true; echo "dry run: nothing published"; exit 0; }
status=0
for url in "$LATEST_DOWNLOAD_URL/appcast.xml" "https://ardia.dev/appcast.xml"; do
  for _ in $(seq 1 18); do
    xml="$(curl -fsSL --max-time 20 "$url" 2>/dev/null || true)"
    grep -q "<sparkle:shortVersionString>$version<" <<<"$xml" && break
    sleep 10
  done
  grep -q "<sparkle:shortVersionString>$version<" <<<"$xml" && echo "PASS  $url lists $version" \
    || { echo "FAIL  $url lists $version"; status=1; }
done
if [ "$channel" = nightly ]; then
  url="$NIGHTLY_DMG_URL"
  size="$(curl -fsSLI --max-time 30 "$url" | awk 'tolower($1) == "content-length:" { n = $2 } END { print n + 0 }')"
  [ "$size" = "$(stat -f %z "$dmg")" ] && echo "PASS  $url is $version's DMG" \
    || { echo "FAIL  $url is $version's DMG (size $size, expected $(stat -f %z "$dmg"))"; status=1; }
  to="$(curl -s -o /dev/null --max-time 15 -w '%{redirect_url}' https://ardia.dev/nightly || true)"
  legacy_nightly_dmg_url="https://github.com/mantrakp04/ardia/releases/download/nightly/Ardia-Nightly.dmg"
  [ "$to" = "$legacy_nightly_dmg_url" ] && to="$(curl -s -o /dev/null --max-time 15 -w '%{redirect_url}' "$legacy_nightly_dmg_url" || true)"
  [ "$to" = "$NIGHTLY_DMG_URL" ] && echo "PASS  https://ardia.dev/nightly leads there" \
    || { echo "FAIL  https://ardia.dev/nightly leads there (goes to ${to:-nothing}: deploy the site, infra/site/nginx.conf)"; status=1; }
fi
tap "$version" || { echo "FAIL  the Homebrew tap's cask is $version"; status=1; }
exit $status
