#!/usr/bin/env bash
# Emit a cargo/CI failure log as chunked ::error:: annotations.
# GitHub caps annotation messages around 4 KB, so the tail is split into
# 25-line chunks. Reads LOG_PATH and ANN_TITLE from the environment
# (positional params would collide with the forbidden-strings grep).
set -u

if [ -z "${LOG_PATH:-}" ] || [ -z "${ANN_TITLE:-}" ]; then
  echo "::error::annotate.sh requires LOG_PATH and ANN_TITLE"
  exit 0
fi

BODY="/tmp/ann_body_$$"
CHUNKS="/tmp/ann_chunk_$$-"

# Prefer everything from the first real error/panic onward; fall back to a
# plain tail when the log never says "error".
awk '/^error|panicked/{f=1} f' "$LOG_PATH" 2>/dev/null | tail -n 100 > "$BODY" || true
if [ ! -s "$BODY" ]; then
  tail -n 25 "$LOG_PATH" > "$BODY" 2>/dev/null || true
fi

split -l 25 "$BODY" "$CHUNKS" 2>/dev/null || true
for chunk in "${CHUNKS}"*; do
  if [ -f "$chunk" ]; then
    sed -e 's/%/%25/g' -e 's/$/%0A/' "$chunk" | tr -d '\012' |
      sed "s/^/::error title=${ANN_TITLE}::/" || true
  fi
done

echo "::error::${ANN_TITLE} failed — log tail is in the annotations above"
rm -f "$BODY" "${CHUNKS}"* 2>/dev/null || true
exit 0
