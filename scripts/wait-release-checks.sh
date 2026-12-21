#!/usr/bin/env bash
set -euo pipefail
SOURCE_SHA=${1:?Release source commit is required}
if [[ ! "$SOURCE_SHA" =~ ^[0-9a-f]{40}$ ]]; then
  echo "Release source must be a full commit SHA" >&2
  exit 1
fi
WORKFLOWS=(ci.yml supply-chain.yml)
for WORKFLOW in "${WORKFLOWS[@]}"; do
  if [ ! -f ".github/workflows/${WORKFLOW}" ]; then
    echo "Release check workflow ${WORKFLOW} is not in .github/workflows" >&2
    exit 1
  fi
done
API_FAILURES=0
while [ "$SECONDS" -lt 3600 ]; do
  READY=true
  for WORKFLOW in "${WORKFLOWS[@]}"; do
    if ! STATE=$(gh api --method GET "repos/${GH_REPO}/actions/workflows/${WORKFLOW}/runs" \
      -f head_sha="$SOURCE_SHA" -f branch=main -f event=push -f per_page=1 \
      --jq '.workflow_runs[0] | if .status == "completed" then "completed \(.conclusion)" else .status // "missing" end' 2>/dev/null); then
      API_FAILURES=$((API_FAILURES + 1))
      echo "${WORKFLOW} at ${SOURCE_SHA}: API error (${API_FAILURES} of 3)" >&2
      if [ "$API_FAILURES" -ge 3 ]; then
        echo "Release blocked: could not read ${WORKFLOW} runs at ${SOURCE_SHA}" >&2
        exit 1
      fi
      READY=false
      break
    fi
    echo "${WORKFLOW} at ${SOURCE_SHA}: ${STATE}" >&2
    case "$STATE" in
      'completed success') ;;
      'completed cancelled')
        echo "Release blocked: the ${WORKFLOW} run at ${SOURCE_SHA} was cancelled. Rerun it for that commit, then retry Release." >&2
        exit 1
        ;;
      missing|queued|in_progress|waiting|pending|requested) READY=false ;;
      *)
        echo "Release blocked by ${WORKFLOW}: ${STATE}" >&2
        exit 1
        ;;
    esac
  done
  if [ "$READY" = true ]; then
    exit 0
  fi
  sleep 30
done
echo "Timed out waiting for release checks at ${SOURCE_SHA}" >&2
exit 1
