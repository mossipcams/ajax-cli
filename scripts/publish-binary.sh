#!/usr/bin/env bash
set -euo pipefail

: "${GITHUB_SHA:?GITHUB_SHA is required}"

if [[ "${RELEASE_CREATED:-}" == "true" ]]; then
  CHANNEL="release"
  TAG="${RELEASE_TAG:?RELEASE_TAG is required when a release was created}"
else
  CHANNEL="dev"
  TAG="dev"
fi

ARCH="$(uname -m)"
[[ "$ARCH" == "arm64" ]] && ARCH="aarch64"
ASSET="ajax-cli-${ARCH}-macos"
OUT="$(mktemp -d)"

AJAX_BUILD_COMMIT="$GITHUB_SHA" AJAX_BUILD_CHANNEL="$CHANNEL" \
  cargo build --release --locked -p ajax-cli
cp target/release/ajax-cli "$OUT/$ASSET"
"$OUT/$ASSET" --version | grep -q "($CHANNEL $GITHUB_SHA)"
(cd "$OUT" && shasum -a 256 "$ASSET" >"$ASSET.sha256")

if [[ "$CHANNEL" == "dev" ]]; then
  if ! gh release view dev >/dev/null 2>&1; then
    gh release create dev --prerelease --target "$GITHUB_SHA" \
      --title "Development build" --notes "Rolling build of main."
  fi
  git push --force origin "$GITHUB_SHA:refs/tags/dev"
  gh release edit dev --prerelease --notes "Rolling build of main at $GITHUB_SHA."
fi

gh release upload "$TAG" "$OUT/$ASSET" "$OUT/$ASSET.sha256" --clobber
echo "Published $ASSET ($CHANNEL $GITHUB_SHA) to $TAG"
