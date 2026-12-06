#!/usr/bin/env bash
# Point the AUR package quiet-md-bin at a release and, with --push, publish it.
#
#   packaging/aur/update.sh <version> [--pkgrel N] [--push]
#
# Downloads the release's AppImage, checks it against the release's .sha256 and
# its minisign signature (packaging/update-key.pub), writes pkgver, pkgrel and
# sha256sums into packaging/aur/quiet-md-bin/PKGBUILD and regenerates .SRCINFO.
# Needs Arch (makepkg) and minisign; .github/workflows/aur.yml runs it in an
# archlinux container on every published release. --push clones
# ssh://aur@aur.archlinux.org/quiet-md-bin.git and pushes the two files; the key
# comes from ~/.ssh/config or AUR_SSH_KEY_FILE.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
pkg="$here/quiet-md-bin"
key="$here/../update-key.pub"
version= pkgrel=1 push=
while [ $# -gt 0 ]; do
  case $1 in
    --push) push=1 ;;
    --pkgrel) pkgrel=$2; shift ;;
    -*) echo "unknown option $1" >&2; exit 2 ;;
    *) version=${1#v} ;;
  esac
  shift
done
[ -n "$version" ] || { sed -n '2,12s/^# \{0,1\}//p' "$0"; exit 2; }
command -v makepkg >/dev/null || { echo "makepkg not found: run this on Arch (or let aur.yml do it)" >&2; exit 1; }
command -v minisign >/dev/null || { echo "minisign not found" >&2; exit 1; }

image="pawmd-$version-x86_64.AppImage"
base="https://github.com/s1dashu/quiet-md/releases/download/v$version"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
# A release's assets can land a little after it is published: retry for ~10 minutes.
for i in $(seq 1 20); do
  if curl -fsSL -o "$work/$image" "$base/$image" && curl -fsSL -o "$work/$image.sha256" "$base/$image.sha256" \
     && curl -fsSL -o "$work/$image.minisig" "$base/$image.minisig"; then break; fi
  [ "$i" = 20 ] && { echo "release v$version has no $image (or its .sha256/.minisig)" >&2; exit 1; }
  echo "waiting for v$version assets ($i/20)"; sleep 30
done
sum=$(sha256sum "$work/$image" | cut -d' ' -f1)
published=$(cut -d' ' -f1 "$work/$image.sha256")
[ "$sum" = "$published" ] || { echo "sha256 mismatch: downloaded $sum, release says $published" >&2; exit 1; }
minisign -Vq -p "$key" -m "$work/$image" -x "$work/$image.minisig"
echo "$image: sha256 $sum, signature verified"

sed -i -e "s/^pkgver=.*/pkgver=$version/" -e "s/^pkgrel=.*/pkgrel=$pkgrel/" \
  -e "s/^sha256sums=.*/sha256sums=('$sum')/" "$pkg/PKGBUILD"
(cd "$pkg" && makepkg --printsrcinfo > .SRCINFO)
grep -q "pkgver = $version\$" "$pkg/.SRCINFO" && grep -q "sha256sums = $sum\$" "$pkg/.SRCINFO" \
  || { echo ".SRCINFO did not pick up the new version" >&2; exit 1; }

[ -n "$push" ] || { echo "updated $pkg (not pushed)"; exit 0; }
if [ -n "${AUR_SSH_KEY_FILE:-}" ]; then
  export GIT_SSH_COMMAND="ssh -i $AUR_SSH_KEY_FILE -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new"
fi
git clone -q ssh://aur@aur.archlinux.org/quiet-md-bin.git "$work/aur"
cp "$pkg/PKGBUILD" "$pkg/.SRCINFO" "$work/aur/"
cd "$work/aur"
git add PKGBUILD .SRCINFO
if git diff --cached --quiet; then echo "AUR already has $version-$pkgrel"; exit 0; fi
git -c user.name=PawMD -c user.email=sidashu233@gmail.com commit -qm "Update to $version-$pkgrel"
git push -q origin HEAD:master
echo "pushed quiet-md-bin $version-$pkgrel to the AUR"
