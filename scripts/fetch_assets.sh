#!/usr/bin/env bash
# Download the offline assets of tmap: land, borders, places and DB-IP MMDB.
# A valid file that already exists is kept; --force re-downloads everything.
set -u

ASSETS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/assets"
FORCE=0
[ "${1:-}" = "--force" ] && FORCE=1

NE_="https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson"
GEOJSON=(
  "land.geojson:$NE/ne_110m_land.geojson"
  "borders.geojson:$NE/ne_110m_admin_0_boundary_lines_land.geojson"
  "countries.geojson:$NE/ne_110m_admin_0_countries.geojson"
  "cities.geojson:$NE/ne_50m_populated_places.geojson"
)

valid() {
  local name="$1" path="$2"
  [ -s "$path" ] || return 1
  case "$name" in
    *.geojson) grep -aq '"features"' "$path" ;;
    *.mmdb)
      # The metadata marker sits at the end of a MaxMind DB file.
      tail -c 131072 "$path" | grep -aq $'\xab\xcd\xefMaxMind.com'
      ;;
  esac
}

fetch() {
  local url="$1" dest="$2" tmp="${2}.tmp"
  curl -fsSL --retry 2 --max-time 120 "$url" -o "$tmp" || return 1
  mv -f "$tmp" "$dest"
}

mkdir -p "$ASSETS_DIR"
failed=0

for entry in "${GEOJSON[@]}"; do
  name="${entry%%:*}"
  url="${entry#*:}"
  dest="$ASSETS_DIR/$name"
  if [ "$FORCE" -eq 0 ] && valid "$name" "$dest"; then
    echo "$name: kept $dest"
    continue
  fi
  if fetch "$url" "$dest" && valid "$name" "$dest"; then
    echo "$name: $(wc -c < "$dest") bytes"
  else
    echo "error: cannot fetch $name" >&2
    failed=1
  fi
done

# DB-IP publishes monthly; try the current month and three older ones.
for spec in "dbip-city-lite.mmdb:city" "dbip-asn-lite.mmdb:asn"; do
  name="${spec%%:*}"
  kind="${spec#*:}"
  dest="$ASSETS_DIR/$name"
  if [ "$FORCE" -eq 0 ] && valid "$name" "$dest"; then
    echo "$name: kept $dest"
    continue
  fi
  ok=0
  for months_back in 0 1 2 3; do
    ym="$(date -u -d "-$months_back month" +%Y-%m)"
    url="https://download.db-ip.com/free/dbip-${kind}-lite-${ym}.mmdb.gz"
    tmp="$ASSETS_DIR/${name}.gz"
    if curl -fsSL --retry 2 --max-time 180 "$url" -o "$tmp"; then
      if gzip -dc "$tmp" > "${dest}.tmp" && valid "$name" "${dest}.tmp"; then
        mv -f "${dest}.tmp" "$dest"
        rm -f "$tmp"
        echo "$name: $(wc -c < "$dest") bytes <- $url"
        ok=1
        break
      fi
    fi
    rm -f "$tmp" "${dest}.tmp"
  done
  if [ "$ok" -eq 0 ]; then
    echo "error: cannot fetch $name" >&2
    failed=1
  fi
done

exit "$failed"
