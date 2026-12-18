#!/usr/bin/env bash
# =============================================================================
# Arsenal - Quickstart Installer
# =============================================================================
#
# One-command setup for evaluating Arsenal locally.
# Detects Docker or Podman, reads credentials from the environment, downloads the
# compose file, and starts the full stack.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/IndentiaPlatform/arsenal/main/scripts/install.sh | bash
#
# Options go on the `bash` side of the pipe: `AK_X=1 curl ... | bash` sets
# the variable for curl only, and the installer never sees it (#4313).
#   curl -fsSL <url> | AK_HTTP_PORT=8080 bash
#
# Or run directly:
#   bash scripts/install.sh
#
# Options (environment variables):
#   INSTALL_DIR       - Where to create the project directory (default: ./arsenal)
#   AK_VERSION        - Version to install (default: latest)
#   AK_HTTP_PORT      - HTTP port (default: 30080, the compose file's default)
#   AK_HTTPS_PORT     - HTTPS port (default: 30443)
#   INDENTIADB_URL, ARSENAL_TENANT - configured registry destination
#   INDENTIADB_TOKEN, JWT_SECRET, ADMIN_PASSWORD, AK_WEBHOOK_SECRET_KEY - from your secret manager
#   AK_SKIP_START     - Set to 1 to generate files without starting (default: 0)
#   AK_MINIMAL        - Set to 1 to pull only the core images
#   AK_DTRACK         - Set to 1 to also run Dependency-Track (the compose
#                       `dtrack` profile; a heavy Java service, off by default)
#
# Requirements:
#   - Docker 20.10+ with Compose V2, or Podman 4+ with podman-compose or
#     `podman compose`
#   - 2 GB RAM minimum (4 GB recommended with scanners enabled)
#   - Ports 30080 and 30443 available (configurable). Rootless Podman cannot
#     publish ports below 1024 without a sysctl change.
#
# =============================================================================
set -euo pipefail

# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------

INSTALL_DIR="${INSTALL_DIR:-./arsenal}"
AK_VERSION="${AK_VERSION:-latest}"
AK_HTTP_PORT="${AK_HTTP_PORT:-30080}"
AK_HTTPS_PORT="${AK_HTTPS_PORT:-30443}"

AK_SKIP_START="${AK_SKIP_START:-0}"
AK_MINIMAL="${AK_MINIMAL:-0}"
AK_DTRACK="${AK_DTRACK:-0}"

REPO_BASE="https://raw.githubusercontent.com/IndentiaPlatform/arsenal/main"

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

info()  { printf "\033[1;34m==>\033[0m %s\n" "$*"; }
ok()    { printf "\033[1;32m==>\033[0m %s\n" "$*"; }
warn()  { printf "\033[1;33m==>\033[0m %s\n" "$*" >&2; }
die()   { printf "\033[1;31mError:\033[0m %s\n" "$*" >&2; exit 1; }

# ---------------------------------------------------------------------------
# Pre-flight checks
# ---------------------------------------------------------------------------

info "Artifact Keeper Quickstart Installer"
echo ""

# Detect container runtime. A docker CLI whose daemon cannot be reached (not
# running, or no permission on its socket) is skipped in favour of Podman when
# Podman is installed, instead of stopping the install.
docker_usable() { command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; }
podman_present() { command -v podman >/dev/null 2>&1; }
COMPOSE_CMD=""
if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1 \
    && { docker_usable || ! podman_present; }; then
    COMPOSE_CMD="docker compose"
    info "Found Docker with Compose V2"
elif command -v docker >/dev/null 2>&1 && command -v docker-compose >/dev/null 2>&1 \
    && { docker_usable || ! podman_present; }; then
    COMPOSE_CMD="docker-compose"
    info "Found Docker with docker-compose"
elif command -v podman >/dev/null 2>&1 && command -v podman-compose >/dev/null 2>&1; then
    COMPOSE_CMD="podman-compose"
    info "Found Podman with podman-compose"
elif command -v podman >/dev/null 2>&1 && podman compose version >/dev/null 2>&1; then
    COMPOSE_CMD="podman compose"
    info "Found Podman with Compose"
else
    echo ""
    die "No container runtime found.

Artifact Keeper requires Docker or Podman to run.

Install Docker:
  Linux:   https://docs.docker.com/engine/install/
  macOS:   https://docs.docker.com/desktop/install/mac-install/
  Windows: https://docs.docker.com/desktop/install/windows-install/

Or install Podman:
  https://podman.io/docs/installation"
fi

# Check if Docker daemon is running
if echo "$COMPOSE_CMD" | grep -q "docker"; then
    if ! docker info >/dev/null 2>&1; then
        die "Docker is installed but the daemon is not running.
Start it with: sudo systemctl start docker (Linux) or open Docker Desktop (macOS/Windows)."
    fi
fi

# Check port availability
for port in "$AK_HTTP_PORT" "$AK_HTTPS_PORT"; do
    if command -v lsof >/dev/null 2>&1; then
        if lsof -i :"$port" -sTCP:LISTEN >/dev/null 2>&1; then
            warn "Port $port is already in use. Set AK_HTTP_PORT/AK_HTTPS_PORT to use different ports."
            warn "Example: AK_HTTP_PORT=8080 AK_HTTPS_PORT=8443 bash install.sh"
        fi
    fi
done

# ---------------------------------------------------------------------------
# Keep secrets out of the installation directory and logs.
if [ "$AK_SKIP_START" != "1" ]; then
    export ADMIN_PASSWORD="${ADMIN_PASSWORD:-${AK_ADMIN_PASSWORD:-}}"
    : "${INDENTIADB_URL:?Set the IndentiaDB origin}" "${ARSENAL_TENANT:?Set a dedicated tenant}"
    : "${INDENTIADB_TOKEN:?Set this in the environment}" "${JWT_SECRET:?Set this in the environment}" "${ADMIN_PASSWORD:?Set this in the environment}" "${AK_WEBHOOK_SECRET_KEY:?Set this in the environment}"
fi

# ---------------------------------------------------------------------------
# Create project directory
# ---------------------------------------------------------------------------

if [ -d "$INSTALL_DIR" ]; then
    if [ -f "$INSTALL_DIR/docker-compose.yml" ]; then
        warn "Directory $INSTALL_DIR already exists with a compose file."
        warn "To reinstall, remove it first: rm -rf $INSTALL_DIR"
        die "Installation directory already exists."
    fi
fi

mkdir -p "$INSTALL_DIR"
cd "$INSTALL_DIR"
INSTALL_DIR="$(pwd)"

info "Installing to $INSTALL_DIR"

# ---------------------------------------------------------------------------
# Download compose file and supporting files from the repo
# ---------------------------------------------------------------------------

info "Downloading configuration files..."

# Download the main compose file
curl -fsSL "$REPO_BASE/docker-compose.yml" -o docker-compose.yml

# Download supporting files
mkdir -p docker
curl -fsSL "$REPO_BASE/docker/Caddyfile" -o docker/Caddyfile
curl -fsSL "$REPO_BASE/docker/init-dtrack.sh" -o docker/init-dtrack.sh
chmod +x docker/init-dtrack.sh

# ---------------------------------------------------------------------------
# Write .env file
# ---------------------------------------------------------------------------

info "Writing configuration..."

cat > .env <<ENVEOF
# Artifact Keeper configuration
# Generated by the quickstart installer on $(date -u +"%Y-%m-%d %H:%M:%S UTC")

# Version (omit the "v" prefix)
ARTIFACT_KEEPER_VERSION=${AK_VERSION}

# Supply INDENTIADB_URL and ARSENAL_TENANT in the environment.
# Inject INDENTIADB_TOKEN, JWT_SECRET, ADMIN_PASSWORD and AK_WEBHOOK_SECRET_KEY from your secret manager.

# IndentiaDB search listener
# INDENTIADB_SEARCH_URL=https://search.example.org:9200
# INDENTIADB_SEARCH_INDEX_PREFIX=arsenal-

# Ports
HTTP_PORT=${AK_HTTP_PORT}
HTTPS_PORT=${AK_HTTPS_PORT}

# Site address (set to your domain for automatic TLS via Let's Encrypt)
SITE_ADDRESS=localhost

# Environment
ENVIRONMENT=production
RUST_LOG=info

# Dependency-Track runs only with the compose "dtrack" profile, so the
# integration flag and the profile are set together (re-run with AK_DTRACK=1,
# or set both here, to enable it).
DEPENDENCY_TRACK_ENABLED=false
ENVEOF

if [ "$AK_DTRACK" = "1" ] && [ "$AK_MINIMAL" != "1" ]; then
    sed -i.bak 's/^DEPENDENCY_TRACK_ENABLED=false$/DEPENDENCY_TRACK_ENABLED=true/' .env
    rm -f .env.bak
    echo "COMPOSE_PROFILES=dtrack" >> .env
    info "Dependency-Track enabled (compose profile: dtrack)"
fi
if [ "$AK_MINIMAL" = "1" ]; then
    info "Minimal mode: only the core images are pre-pulled"
fi

# ---------------------------------------------------------------------------
# Pull images and start
# ---------------------------------------------------------------------------

if [ "$AK_SKIP_START" = "1" ]; then
    ok "Configuration written to $INSTALL_DIR"
    echo ""
    echo "  To start: cd $INSTALL_DIR && $COMPOSE_CMD up -d"
    echo "  Then open http://localhost:${AK_HTTP_PORT} and log in as admin with the"
    echo "  ADMIN_PASSWORD from the environment (applied on the first start only)."
    echo ""
    exit 0
fi

info "Pulling container images (this may take a few minutes)..."

if [ "$AK_MINIMAL" = "1" ]; then
    # Skip scanner services
    $COMPOSE_CMD pull backend web caddy 2>&1 | tail -1
else
    $COMPOSE_CMD pull 2>&1 | tail -1
fi

info "Starting Artifact Keeper..."
$COMPOSE_CMD up -d

# ---------------------------------------------------------------------------
# Wait for health
# ---------------------------------------------------------------------------

info "Waiting for services to be ready..."

BACKEND_READY=0
for i in $(seq 1 60); do
    if curl -sf "http://localhost:${AK_HTTP_PORT}/health" >/dev/null 2>&1 || \
       curl -sf "http://localhost:${AK_HTTP_PORT}/livez" >/dev/null 2>&1; then
        BACKEND_READY=1
        break
    fi
    printf "."
    sleep 2
done
echo ""

if [ "$BACKEND_READY" = "0" ]; then
    warn "Services are still starting up. Check status with:"
    echo "  cd $INSTALL_DIR && $COMPOSE_CMD ps"
    echo "  cd $INSTALL_DIR && $COMPOSE_CMD logs backend"
    echo ""
fi

# ---------------------------------------------------------------------------
# Done
# ---------------------------------------------------------------------------

echo ""
ok "Artifact Keeper is running!"
echo ""
echo "  Web UI:    http://localhost:${AK_HTTP_PORT}"
echo "  API:       http://localhost:${AK_HTTP_PORT}/api/v1"
echo "  Swagger:   http://localhost:${AK_HTTP_PORT}/swagger-ui (set ENABLE_SWAGGER=true to serve it)"
echo ""
echo "  Username:  admin"
echo "  Use the initial ADMIN_PASSWORD you supplied, then change it in the UI."
echo ""
echo "  Manage:"
echo "    cd $INSTALL_DIR"
echo "    $COMPOSE_CMD ps          # status"
echo "    $COMPOSE_CMD logs -f     # logs"
echo "    $COMPOSE_CMD down        # stop"
echo "    $COMPOSE_CMD up -d       # start"
echo ""
echo "  Docs: https://github.com/IndentiaPlatform/arsenal/tree/main/docs"
echo ""

# Try to open browser (best effort, non-blocking)
if [ "$BACKEND_READY" = "1" ]; then
    if command -v open >/dev/null 2>&1; then
        open "http://localhost:${AK_HTTP_PORT}" 2>/dev/null || true
    elif command -v xdg-open >/dev/null 2>&1; then
        xdg-open "http://localhost:${AK_HTTP_PORT}" 2>/dev/null || true
    fi
fi
