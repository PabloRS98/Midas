#!/bin/sh
set -eu

DATA_DIR="${DATA_DIR:-/data}"
BACKUPS_DIR="${BACKUPS_DIR:-${DATA_DIR}/backups}"
ATTACHMENTS_DIR="${ATTACHMENTS_DIR:-${DATA_DIR}/attachments}"

if [ "$(id -u)" -eq 0 ]; then
    # Only chown if /data is not already owned by uid 1000 (avoids
    # CAP_DAC_OVERRIDE errors on uid-1000 0600 files when cap_drop: ALL is set).
    if [ "$(stat -c %u "$DATA_DIR" 2>/dev/null || echo 0)" != "1000" ]; then
        chown -R appuser:appuser "$DATA_DIR" 2>/dev/null || true
    fi
    gosu appuser mkdir -p "$BACKUPS_DIR" "$ATTACHMENTS_DIR"
    exec gosu appuser "$@"
fi

mkdir -p "$DATA_DIR" "$BACKUPS_DIR" "$ATTACHMENTS_DIR"
exec "$@"
