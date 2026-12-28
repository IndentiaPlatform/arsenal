#!/bin/sh
# Test: Retroactive sync via policy evaluation
# Uploads an artifact before creating a sync policy and verifies that the
# pre-existing artifact reaches the destination with its bytes intact.
set -e

PEER_A_URL="http://backend-peer-a:8080"
PEER_B_URL="http://backend-peer-b:8080"

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------
log()  { echo "==> $1"; }
pass() { echo "  [PASS] $1"; }
fail() { echo "  [FAIL] $1"; exit 1; }

# Throwaway e2e admin credential: compose injects ADMIN_PASS into the
# mesh-test container from the repository-root .env.test (#3490).
: "${ADMIN_PASS:?ADMIN_PASS is not set (the mesh-test service reads it from .env.test)}"
LOGIN_BODY=$(jq -cn --arg p "$ADMIN_PASS" '{username: "admin", password: $p}')
: "${PEER_B_API_KEY:?PEER_B_API_KEY is not set (run-all-mesh-tests.sh mints it)}"

# Poll GET <url> with <token> until it returns 200 or MESH_SYNC_TIMEOUT_SECS
# (default 120) elapses. Prints the last HTTP status. The sync worker ticks
# every 10s, but a fresh peer and the retry backoff can delay the first
# transfer, so a single fixed sleep both under- and over-waits (#1936).
wait_for_http_200() {
  _url="$1"; _token="$2"; _deadline=$(( $(date +%s) + ${MESH_SYNC_TIMEOUT_SECS:-120} ))
  while :; do
    _code=$(curl -s -o /dev/null -w "%{http_code}" "$_url" -H "Authorization: Bearer $_token")
    if [ "$_code" = "200" ] || [ "$(date +%s)" -ge "$_deadline" ]; then
      echo "$_code"; return 0
    fi
    sleep 5
  done
}

# ---------------------------------------------------------------------------
# 1. Login to both peers
# ---------------------------------------------------------------------------
log "Logging in to peer-a..."
PEER_A_TOKEN=$(curl -sf -X POST "$PEER_A_URL/api/v1/auth/login" \
  -H 'Content-Type: application/json' \
  -d "$LOGIN_BODY" | jq -r '.access_token')

[ -n "$PEER_A_TOKEN" ] && [ "$PEER_A_TOKEN" != "null" ] \
  && pass "peer-a login succeeded" \
  || fail "peer-a login failed"

log "Logging in to peer-b..."
PEER_B_TOKEN=$(curl -sf -X POST "$PEER_B_URL/api/v1/auth/login" \
  -H 'Content-Type: application/json' \
  -d "$LOGIN_BODY" | jq -r '.access_token')

[ -n "$PEER_B_TOKEN" ] && [ "$PEER_B_TOKEN" != "null" ] \
  && pass "peer-b login succeeded" \
  || fail "peer-b login failed"

# ---------------------------------------------------------------------------
# 2. Create repository on both peers
# ---------------------------------------------------------------------------
REPO_KEY="retro-sync-test"

log "Creating repository '$REPO_KEY' on peer-a..."
curl -sf -X POST "$PEER_A_URL/api/v1/repositories" \
  -H "Authorization: Bearer $PEER_A_TOKEN" \
  -H 'Content-Type: application/json' \
  -d "{
    \"key\": \"$REPO_KEY\",
    \"name\": \"Retroactive Sync Test\",
    \"format\": \"generic\",
    \"repo_type\": \"local\",
    \"is_public\": true
  }" >/dev/null 2>&1 || true
pass "repository ensured on peer-a"

log "Creating repository '$REPO_KEY' on peer-b..."
curl -sf -X POST "$PEER_B_URL/api/v1/repositories" \
  -H "Authorization: Bearer $PEER_B_TOKEN" \
  -H 'Content-Type: application/json' \
  -d "{
    \"key\": \"$REPO_KEY\",
    \"name\": \"Retroactive Sync Test\",
    \"format\": \"generic\",
    \"repo_type\": \"local\",
    \"is_public\": true
  }" >/dev/null 2>&1 || true
pass "repository ensured on peer-b"

# ---------------------------------------------------------------------------
# 3. Upload artifact BEFORE any policy exists
# ---------------------------------------------------------------------------
log "Uploading artifact to peer-a (before policy creation)..."
ARTIFACT_CONTENT="retroactive-sync-test-$(date +%s)"
printf '%s' "$ARTIFACT_CONTENT" | curl -sf -X PUT \
  "$PEER_A_URL/api/v1/repositories/$REPO_KEY/artifacts/retro/test-file.bin" \
  -H "Authorization: Bearer $PEER_A_TOKEN" \
  -H 'Content-Type: application/octet-stream' \
  --data-binary @- >/dev/null

pass "artifact uploaded to peer-a (no policy yet, no sync expected)"

# ---------------------------------------------------------------------------
# 4. Register peer-b on peer-a (if not already done)
# ---------------------------------------------------------------------------
log "Ensuring peer-b is registered on peer-a..."
curl -s -X POST "$PEER_A_URL/api/v1/peers" \
  -H "Authorization: Bearer $PEER_A_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{
    "name": "peer-b",
    "endpoint_url": "http://backend-peer-b:8080",
    "region": "us-west-2",
    "api_key": "'"$PEER_B_API_KEY"'"
  }' >/dev/null 2>&1 || true
pass "peer-b registration ensured"

# Get peer-b ID
PEER_B_ID=$(curl -sf -X GET "$PEER_A_URL/api/v1/peers" \
  -H "Authorization: Bearer $PEER_A_TOKEN" | jq -r '
  if .items then
    [.items[] | select(.name == "peer-b" or .endpoint_url == "http://backend-peer-b:8080")][0] | .id // empty
  elif type == "array" then
    [.[] | select(.name == "peer-b" or .endpoint_url == "http://backend-peer-b:8080")][0] | .id // empty
  else empty end')

[ -n "$PEER_B_ID" ] \
  && pass "peer-b ID: $PEER_B_ID" \
  || fail "could not find peer-b in peer list"

# ---------------------------------------------------------------------------
# 5. Add labels to peer-b for policy matching
# ---------------------------------------------------------------------------
log "Adding label to peer-b..."
curl -sf -X POST "$PEER_A_URL/api/v1/peers/$PEER_B_ID/labels/retroactive_env" \
  -H "Authorization: Bearer $PEER_A_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"value": "retro-test"}' >/dev/null || fail "could not label peer-b"
pass "label added to peer-b"

# ---------------------------------------------------------------------------
# 6. Add label to repository for policy matching
# ---------------------------------------------------------------------------
log "Adding label to repository..."
curl -sf -X POST "$PEER_A_URL/api/v1/repositories/$REPO_KEY/labels/retroactive_env" \
  -H "Authorization: Bearer $PEER_A_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"value": "retro-test"}' >/dev/null || fail "could not label the repository"
pass "label added to repository"

# ---------------------------------------------------------------------------
# 7. Verify the destination lacks the artifact, then create the policy
# ---------------------------------------------------------------------------
DESTINATION="$PEER_B_URL/api/v1/repositories/$REPO_KEY/download/retro/test-file.bin"
BEFORE_STATUS=$(curl -sS -o /dev/null -w '%{http_code}' "$DESTINATION" \
  -H "Authorization: Bearer $PEER_B_TOKEN")
[ "$BEFORE_STATUS" = "404" ] || fail "peer-b should lack the pre-existing artifact (HTTP $BEFORE_STATUS)"

log "Creating sync policy..."
POLICY_RESP=$(curl -sf -X POST "$PEER_A_URL/api/v1/sync-policies" \
  -H "Authorization: Bearer $PEER_A_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{
    "name": "retro-sync-policy",
    "enabled": true,
    "repo_selector": {
      "match_labels": {"retroactive_env": "retro-test"}
    },
    "peer_selector": {
      "match_labels": {"retroactive_env": "retro-test"}
    },
    "replication_mode": "push",
    "precedence": 10
  }') || fail "could not create the retroactive sync policy"

POLICY_ID=$(echo "$POLICY_RESP" | jq -r '.id // empty')
[ -n "$POLICY_ID" ] \
  && pass "sync policy created: $POLICY_ID" \
  || fail "sync policy creation did not return an ID"

# ---------------------------------------------------------------------------
# 8. Evaluate policies (triggers retroactive sync)
# ---------------------------------------------------------------------------
log "Evaluating policies..."
EVAL_RESP=$(curl -sf -X POST "$PEER_A_URL/api/v1/sync-policies/evaluate" \
  -H "Authorization: Bearer $PEER_A_TOKEN") || fail "policy evaluation failed"

RETRO_COUNT=$(echo "$EVAL_RESP" | jq -r '.retroactive_tasks_queued // 0')
CREATED_COUNT=$(echo "$EVAL_RESP" | jq -r '.created // 0')

echo "  [INFO] evaluation result: created=$CREATED_COUNT retroactive_tasks=$RETRO_COUNT"

# ---------------------------------------------------------------------------
# 9. Verify the repository now has an active push subscription
# ---------------------------------------------------------------------------
REPO_ID=$(curl -sf "$PEER_A_URL/api/v1/repositories/$REPO_KEY" \
  -H "Authorization: Bearer $PEER_A_TOKEN" | jq -er '.id')
SUBSCRIPTIONS=$(curl -sf "$PEER_A_URL/api/v1/peers/$PEER_B_ID/repositories" \
  -H "Authorization: Bearer $PEER_A_TOKEN")
printf '%s' "$SUBSCRIPTIONS" | jq -e --arg repo "$REPO_ID" \
  'any(.[]; .repository_id == $repo and .sync_enabled and .replication_mode == "push")' >/dev/null \
  || fail "peer-b subscription was not created by the retroactive sync policy"
pass "peer-b is subscribed through the new policy"

# ---------------------------------------------------------------------------
# 10. Wait for the sync worker to deliver the artifact to peer-b
# ---------------------------------------------------------------------------
log "Waiting up to ${MESH_SYNC_TIMEOUT_SECS:-120}s for the artifact to arrive on peer-b..."
DOWNLOAD_STATUS=$(wait_for_http_200 "$DESTINATION" "$PEER_B_TOKEN")
[ "$DOWNLOAD_STATUS" = "200" ] \
  || fail "retroactive artifact not on peer-b after ${MESH_SYNC_TIMEOUT_SECS:-120}s (HTTP $DOWNLOAD_STATUS)"
DOWNLOADED=$(curl -sf "$DESTINATION" -H "Authorization: Bearer $PEER_B_TOKEN")
[ "$DOWNLOADED" = "$ARTIFACT_CONTENT" ] || fail "retroactive artifact bytes differ"
pass "pre-existing artifact synced to peer-b with identical bytes"

echo ""
echo "Retroactive sync test completed successfully."
