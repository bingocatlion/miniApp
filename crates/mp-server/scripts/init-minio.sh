#!/bin/bash
set -e

# MinIO configuration
MINIO_ALIAS="myminio"
MINIO_URL="http://mp-minio:9000"
MINIO_USER="minioadmin"
MINIO_PASS="minioadmin123"

echo "Initializing MinIO..."

# Find the network name
NETWORK_NAME=$(docker network ls --filter "name=backend" --format "{{.Name}}" | head -n 1)
if [ -z "$NETWORK_NAME" ]; then
    NETWORK_NAME="mp_default" 
    if ! docker network inspect $NETWORK_NAME >/dev/null 2>&1; then
         echo "Could not find backend network."
         exit 1
    fi
fi
echo "Using network: $NETWORK_NAME"

# Wait for MinIO to be ready (check from host)
echo "Waiting for MinIO to be ready..."
until curl -s http://localhost:9100/minio/health/live; do
    printf '.'
    sleep 1
done
echo " MinIO is up."

# Run all commands in a single container to persist alias session
echo "Configuring MinIO..."
COMMANDS="
mc alias set $MINIO_ALIAS $MINIO_URL $MINIO_USER $MINIO_PASS;
mc mb --ignore-existing $MINIO_ALIAS/public;
mc mb --ignore-existing $MINIO_ALIAS/private;
mc mb --ignore-existing "$MINIO_ALIAS/mp-exports";
mc anonymous set download $MINIO_ALIAS/public;
mc anonymous set none $MINIO_ALIAS/private;
"

docker run --rm --network $NETWORK_NAME --entrypoint=/bin/sh minio/mc -c "$COMMANDS"

echo "MinIO initialization complete."
