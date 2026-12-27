#!/usr/bin/env bash
# Uploads the archives in dist to the package registry and creates a release that links to them.
set -euo pipefail

VERSION="${CI_COMMIT_TAG#v}"
API="$CI_API_V4_URL/projects/$CI_PROJECT_ID"

cd dist
sha256sum -- *.tar.gz *.zip > SHA256SUMS

LINKS=""
for file in *.tar.gz *.zip SHA256SUMS; do
  url="$API/packages/generic/sigma-rox/$VERSION/$file"
  echo "Uploading $file"
  curl -fsS --retry 3 --header "JOB-TOKEN: $CI_JOB_TOKEN" --upload-file "$file" "$url"
  echo
  LINKS="$LINKS${LINKS:+,}{\"name\":\"$file\",\"url\":\"$url\",\"direct_asset_path\":\"/$file\",\"link_type\":\"package\"}"
done

echo "Creating release $CI_COMMIT_TAG"
curl -fsS --header "JOB-TOKEN: $CI_JOB_TOKEN" --header "Content-Type: application/json" \
  --data "{\"tag_name\":\"$CI_COMMIT_TAG\",\"name\":\"sigma-rox $VERSION\",\"description\":\"Builds for macOS, Linux and Windows. SHA256SUMS has the checksums.\",\"assets\":{\"links\":[$LINKS]}}" \
  "$API/releases"
