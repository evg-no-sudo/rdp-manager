#!/bin/bash
# Publish a signed prerelease from a headless machine. Never copy a private key.
set -euo pipefail
if [[ $# != 3 || ! $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+-(rc|beta)\.[0-9]+$ ]]; then
    echo "Usage: $0 VERSION SOURCE_COMMIT DIST_WITH_NOTES_MD" >&2
    exit 2
fi
version=$1
sha=$(git rev-parse --verify "$2^{commit}")
dist=$(realpath "$3")
repo=evg-no-sudo/rdp-manager
url="git@github.com:$repo.git"
[[ $(git remote get-url origin) == "$url" ]]
tag=v$version
branch="rdpm-release-$version-$(openssl rand -hex 5)"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export GIT_SSH_COMMAND="${GIT_SSH_COMMAND:-$(git config --get core.sshCommand || echo ssh)}"
git show "$sha:data/release-signing-public.pem" >"$work/public.pem"
git show "$sha:Cargo.toml" | grep -Fx "version = \"$version\""
git ls-remote --heads origin | awk -v sha="$sha" '$1==sha {ok=1} END{exit !ok}'
if [[ -n $(git ls-remote origin "refs/tags/$tag") ]]; then
    echo "Tag already exists. Refusing to replace it." >&2
    exit 1
fi
# An orphan commit keeps package blobs out of source history.
stage=$work/stage
git init -q -b "$branch" "$stage"
mkdir -p "$stage/.github/workflows"
for os in ubuntu24.04 ubuntu26.04 debian12 debian13; do
    f="rdp-manager_${version}_${os}_amd64.deb"
    [[ $(dpkg-deb -f "$dist/$f" Version) == "${version%%-*}~${version#*-}" ]]
    cp -- "$dist/$f" "$stage/"
done
image="rdp-manager_${version}_x86_64.AppImage"
arch="rdp-manager-${version/-/}-1-x86_64.pkg.tar.zst"
for f in "$arch" "$image" SHA256SUMS SHA256SUMS.sig notes.md; do
    test -s "$dist/$f"
    cp -- "$dist/$f" "$stage/"
done
git -C "$stage" config user.name "RDP Manager Releases"
git -C "$stage" config user.email "evg-no-sudo@users.noreply.github.com"
cd "$stage"
openssl pkeyutl -verify -pubin -rawin -inkey "$work/public.pem" -in SHA256SUMS -sigfile SHA256SUMS.sig
diff -u <(printf '%s\n' *.deb "$arch" "$image" | LC_ALL=C sort) <(cut -c67- SHA256SUMS | LC_ALL=C sort)
sha256sum --strict -c SHA256SUMS
sha256sum "$image" > "$image.sha256"
cat >.github/workflows/beta.yml <<'YAML'
name: Publish signed Beta
on:
  push:
    branches: ['BRANCH_NAME']
permissions:
  contents: write
jobs:
  publish:
    if: github.repository == 'evg-no-sudo/rdp-manager'
    runs-on: ubuntu-latest
    timeout-minutes: 10
    env:
      TAG: 'TAG_NAME'
      SOURCE: 'SOURCE_SHA'
      GH_REPO: evg-no-sudo/rdp-manager
    steps:
      - name: Verify the tag, signature and every release file
        shell: bash
        run: |
          set -euo pipefail
          git init -q
          git remote add origin "https://github.com/$GH_REPO.git"
          git fetch --no-tags --depth=1 origin "$GITHUB_REF:refs/heads/stage" "refs/tags/$TAG:refs/tags/$TAG"
          test "$(git rev-parse refs/heads/stage)" = "$GITHUB_SHA"
          test "$(git rev-parse "$TAG^{commit}")" = "$SOURCE"
          git checkout --detach "$GITHUB_SHA"
          git show "$SOURCE:data/release-signing-public.pem" > "$RUNNER_TEMP/public.pem"
          openssl pkeyutl -verify -pubin -rawin -inkey "$RUNNER_TEMP/public.pem" -in SHA256SUMS -sigfile SHA256SUMS.sig
          diff -u <(printf '%s\n' *.deb *.pkg.tar.zst *.AppImage | LC_ALL=C sort) <(cut -c67- SHA256SUMS | LC_ALL=C sort)
          sha256sum --strict -c SHA256SUMS
          sha256sum --strict -c *.AppImage.sha256
      - name: Publish only to Beta
        env:
          GH_TOKEN: ${{ github.token }}
        shell: bash
        run: |
          set -euo pipefail
          gh release create "$TAG" --verify-tag --prerelease --latest=false --title "Linux RDP Manager ${TAG#v}" --notes-file notes.md *.deb *.pkg.tar.zst *.AppImage *.AppImage.sha256 SHA256SUMS SHA256SUMS.sig
          gh release view "$TAG" --json isDraft,isPrerelease,assets | jq -e '(.isDraft|not) and .isPrerelease and (.assets | length == 9)'
YAML
sed -i "s/BRANCH_NAME/$branch/g;s/TAG_NAME/$tag/g;s/SOURCE_SHA/$sha/g" .github/workflows/beta.yml
git add -f .github/workflows/beta.yml notes.md SHA256SUMS SHA256SUMS.sig *.deb *.pkg.tar.zst *.AppImage *.AppImage.sha256
git commit -qm "Stage signed $tag for GitHub Releases"
printf 'Staging branch %s at %s\n' "$branch" "$(git rev-parse HEAD)"
git fetch -q --no-tags "$OLDPWD" "$sha"
git push --atomic "$url" "$sha:refs/tags/$tag" "HEAD:refs/heads/$branch"
stage_sha=$(git rev-parse HEAD)
cd "$OLDPWD"
for attempt in {1..40}; do
    sleep 15
    if python3 scripts/verify-beta.py "$version" "$dist" >"$work/check.log" 2>&1; then
        cat "$work/check.log"
        git push --force-with-lease="refs/heads/$branch:$stage_sha" origin ":refs/heads/$branch"
        exit 0
    fi
done
cat "$work/check.log" >&2
echo "Check GitHub Actions for $branch. Tag and staging branch retained." >&2
exit 1
