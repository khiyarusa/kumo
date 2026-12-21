#!/bin/bash
# Periodically removes work directories of already-published chapters to keep disk usage bounded.
cd "${KUMO_BASE:-/home/ubuntu/kumo-pipeline}" || exit 0
while true; do
  for d in work/*/mytrans/ch*; do
    [ -d "$d" ] || continue
    if [ -f "$d/kumo/publish.done" ]; then
      rm -rf "$d"
    fi
  done
  sleep 180
done
