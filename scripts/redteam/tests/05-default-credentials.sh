#!/bin/bash
# Red Team Test 05: Default Credentials
# Tests whether default/well-known credentials are still active in production.
# Checks admin login and peer API key.

source "$(dirname "$0")/../lib.sh"

set -uo pipefail

header "Default Credentials Testing"

# --- Test 1: Is the CONFIGURED admin password itself a well-known default? ---
#
# ADMIN_PASS is the credential this stack was deployed with (lib.sh reads it
# from the environment), so a successful login with it is the control that the
# whole authenticated half of this suite depends on — not evidence of anything.
# Reporting it as "default credentials are active" is how this check produced a
# standing CRITICAL against every e2e run (#3491, #3490). The question worth
# asking is whether that configured value is one of the well-known defaults the
# backend itself refuses to treat as a final password
# (`is_insecure_default_password` in backend/src/main.rs).
WELL_KNOWN_DEFAULTS="admin password changeme admin123 Password1 letmein welcome 123456 admin1234 default"

ADMIN_PASS_IS_WELL_KNOWN=false
for known in $WELL_KNOWN_DEFAULTS; do
    if [ "$(printf '%s' "$ADMIN_PASS" | tr '[:upper:]' '[:lower:]')" = "$(printf '%s' "$known" | tr '[:upper:]' '[:lower:]')" ]; then
        ADMIN_PASS_IS_WELL_KNOWN=true
        break
    fi
done

info "Checking the configured admin credential (${ADMIN_USER}:***)"

LOGIN_RESPONSE=$(curl -s -w "\n%{http_code}" -X POST \
    -H "Content-Type: application/json" \
    -d "{\"username\":\"${ADMIN_USER}\",\"password\":\"${ADMIN_PASS}\"}" \
    "${REGISTRY_URL}/api/v1/auth/login" 2>&1) || true

LOGIN_BODY=$(echo "$LOGIN_RESPONSE" | head -n -1)
LOGIN_STATUS=$(echo "$LOGIN_RESPONSE" | tail -n 1)

if [ "$LOGIN_STATUS" = "200" ] && [ "$ADMIN_PASS_IS_WELL_KNOWN" = true ]; then
    fail "Configured admin password is a well-known default and is accepted - HTTP 200"
    add_finding "CRITICAL" "default-creds/admin-login" \
        "The admin account's configured password is one of the well-known defaults (admin, password, changeme, ...) and logs in successfully. An attacker can gain full administrative access to the registry. Change the admin password immediately." \
        "POST /api/v1/auth/login as ${ADMIN_USER} with a well-known default password returned HTTP 200."
elif [ "$LOGIN_STATUS" = "200" ]; then
    pass "Configured admin credential works and is not a well-known default"
elif [ "$LOGIN_STATUS" = "401" ] || [ "$LOGIN_STATUS" = "403" ]; then
    warn "Configured admin credential was rejected (HTTP ${LOGIN_STATUS}); the authenticated checks in this suite will skip"
else
    warn "Unexpected response for admin login: HTTP ${LOGIN_STATUS}"
    info "Response: $(echo "$LOGIN_BODY" | head -c 300)"
fi

# --- Test 2: Try other common default credential pairs ---
info "Trying additional common credential pairs..."

CRED_PAIRS="admin:admin admin:password admin:changeme root:root root:admin"

for pair in $CRED_PAIRS; do
    username="${pair%%:*}"
    password="${pair#*:}"

    RESP=$(curl -s -o /dev/null -w "%{http_code}" -X POST \
        -H "Content-Type: application/json" \
        -d "{\"username\":\"${username}\",\"password\":\"${password}\"}" \
        "${REGISTRY_URL}/api/v1/auth/login" 2>&1) || true

    if [ "$RESP" = "200" ]; then
        fail "Default credentials accepted: ${username}:${password}"
        add_finding "CRITICAL" "default-creds/common-pair-${username}" \
            "Common default credentials (${username}:${password}) are active. Change the password immediately." \
            "POST /api/v1/auth/login with username=${username} returned HTTP 200"
    else
        pass "Credentials rejected: ${username}:${password} (HTTP ${RESP})"
    fi
done

# --- Test 3: Peer API key with default value ---
info "Testing default peer API key (change-me-in-production)"

PEER_RESPONSE=$(curl -s -w "\n%{http_code}" -X POST \
    -H "Content-Type: application/json" \
    -H "X-API-Key: change-me-in-production" \
    -d '{"name":"redteam-probe","endpoint_url":"http://attacker.example.com:8080"}' \
    "${REGISTRY_URL}/api/v1/peers/announce" 2>&1) || true

PEER_BODY=$(echo "$PEER_RESPONSE" | head -n -1)
PEER_STATUS=$(echo "$PEER_RESPONSE" | tail -n 1)

if [ "$PEER_STATUS" = "200" ] || [ "$PEER_STATUS" = "201" ]; then
    fail "Default peer API key accepted (change-me-in-production) - HTTP ${PEER_STATUS}"
    add_finding "CRITICAL" "default-creds/peer-api-key" \
        "Default peer API key (change-me-in-production) is active. An attacker could register a malicious peer node and intercept or inject artifacts into the mesh network." \
        "POST /api/v1/peers/announce with X-API-Key: change-me-in-production returned HTTP ${PEER_STATUS}. Body: $(echo "$PEER_BODY" | head -c 500)"
elif [ "$PEER_STATUS" = "401" ] || [ "$PEER_STATUS" = "403" ]; then
    pass "Default peer API key rejected (HTTP ${PEER_STATUS})"
elif [ "$PEER_STATUS" = "404" ]; then
    info "Peer announce endpoint not found (HTTP 404) - peer mesh may not be enabled"
else
    warn "Unexpected peer announce response: HTTP ${PEER_STATUS}"
    info "Response: $(echo "$PEER_BODY" | head -c 300)"
fi

exit 0
