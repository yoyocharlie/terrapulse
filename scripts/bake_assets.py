#!/usr/bin/env python3
"""
Bake real-world open geodata into compact binary assets embedded in terrapulse:
  - assets/landmask.bin    (720x360 packed bitmask from Natural Earth 50m Land)
  - assets/coastlines.bin  (quantized i16 polylines from Natural Earth 50m Coastline)
  - assets/cables.bin      (quantized i16 subsea cables from TeleGeography API v3)
  - assets/cities.bin      (quantized world cities for night-side lights from NE 50m)
"""

import json
import math
import os
import ssl
import struct
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ASSETS = os.path.join(ROOT, "assets")
os.makedirs(ASSETS, exist_ok=True)

CTX = ssl.create_default_context()


def fetch_json(url: str):
    print(f"Fetching {url} ...")
    req = urllib.request.Request(url, headers={"User-Agent": "terrapulse-baker/0.1"})
    with urllib.request.urlopen(req, timeout=25, context=CTX) as resp:
        return json.loads(resp.read().decode("utf-8"))


def dp_simplify(pts, eps):
    """Douglas-Peucker simplification on (lon, lat) sequences."""
    if len(pts) <= 2:
        return pts
    # Iterative implementation to avoid recursion limits on huge coastlines
    keep = [False] * len(pts)
    keep[0] = True
    keep[-1] = True
    stack = [(0, len(pts) - 1)]
    eps_sq = eps * eps

    while stack:
        start, end = stack.pop()
        if end <= start + 1:
            continue
        x1, y1 = pts[start]
        x2, y2 = pts[end]
        dx = x2 - x1
        dy = y2 - y1
        seg_len_sq = dx * dx + dy * dy
        max_d_sq = -1.0
        idx = -1
        for i in range(start + 1, end):
            px, py = pts[i]
            if seg_len_sq == 0.0:
                d_sq = (px - x1) ** 2 + (py - y1) ** 2
            else:
                t = max(0.0, min(1.0, ((px - x1) * dx + (py - y1) * dy) / seg_len_sq))
                proj_x = x1 + t * dx
                proj_y = y1 + t * dy
                d_sq = (px - proj_x) ** 2 + (py - proj_y) ** 2
            if d_sq > max_d_sq:
                max_d_sq = d_sq
                idx = i
        if max_d_sq > eps_sq and idx != -1:
            keep[idx] = True
            stack.append((start, idx))
            stack.append((idx, end))

    return [p for p, k in zip(pts, keep) if k]


def bake_landmask():
    """Rasterize Natural Earth 50m Land polygons to a 720x360 bitmask (0.5 deg/px)."""
    W, H = 720, 360
    data = fetch_json(
        "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_50m_land.geojson"
    )
    # Extract all polygon rings (outer + holes); even-odd scanline rule handles holes automatically!
    edges_by_row = [[] for _ in range(H)]

    def add_ring(ring):
        n = len(ring)
        if n < 3:
            return
        for i in range(n):
            lon1, lat1 = ring[i][0], ring[i][1]
            lon2, lat2 = ring[(i + 1) % n][0], ring[(i + 1) % n][1]
            # Convert to pixel coords: x in [0, W], y in [0, H] (y=0 is +90N, y=H is -90S)
            x1 = (lon1 + 180.0) / 360.0 * W
            y1 = (90.0 - lat1) / 180.0 * H
            x2 = (lon2 + 180.0) / 360.0 * W
            y2 = (90.0 - lat2) / 180.0 * H
            if y1 == y2:
                continue
            if y1 > y2:
                x1, y1, x2, y2 = x2, y2, x1, y1
            r_start = max(0, int(math.ceil(y1 - 0.5)))
            r_end = min(H - 1, int(math.floor(y2 - 0.5)))
            inv_dy = (x2 - x1) / (y2 - y1)
            for row in range(r_start, r_end + 1):
                yc = row + 0.5
                if y1 <= yc < y2:
                    x_int = x1 + (yc - y1) * inv_dy
                    edges_by_row[row].append(x_int)

    for feat in data.get("features", []):
        geom = feat.get("geometry") or {}
        gtype = geom.get("type")
        coords = geom.get("coordinates") or []
        if gtype == "Polygon":
            for ring in coords:
                add_ring(ring)
        elif gtype == "MultiPolygon":
            for poly in coords:
                for ring in poly:
                    add_ring(ring)

    bits = bytearray((W * H + 7) // 8)
    land_px = 0
    for row in range(H):
        xs = edges_by_row[row]
        if not xs:
            continue
        xs.sort()
        for i in range(0, len(xs) - 1, 2):
            c0 = max(0, int(math.ceil(xs[i] - 0.5)))
            c1 = min(W - 1, int(math.floor(xs[i + 1] - 0.5)))
            for col in range(c0, c1 + 1):
                idx = row * W + col
                bits[idx >> 3] |= 1 << (idx & 7)
                land_px += 1

    out_path = os.path.join(ASSETS, "landmask.bin")
    with open(out_path, "wb") as f:
        f.write(struct.pack("<HH", W, H))
        f.write(bits)
    print(f"Wrote {out_path}: {len(bits) + 4} bytes, land coverage = {land_px / (W * H) * 100:.1f}%")

    # Print tiny 60x20 sanity map
    print("\n--- Landmask Sanity Preview ---")
    for r in range(0, H, 18):
        line = []
        for c in range(0, W, 12):
            idx = r * W + c
            line.append("#" if (bits[idx >> 3] & (1 << (idx & 7))) else ".")
        print("".join(line))


def quantize_lat_lon(lat, lon):
    qlat = max(-9000, min(9000, int(round(lat * 100.0))))
    qlon = max(-18000, min(18000, int(round(lon * 100.0))))
    return qlat, qlon


def bake_coastlines():
    data = fetch_json(
        "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_50m_coastline.geojson"
    )
    lines = []
    total_pts = 0
    for feat in data.get("features", []):
        geom = feat.get("geometry") or {}
        gtype = geom.get("type")
        coords = geom.get("coordinates") or []
        raw_lines = [coords] if gtype == "LineString" else (coords if gtype == "MultiLineString" else [])
        for raw in raw_lines:
            pts = [(p[0], p[1]) for p in raw]
            simp = dp_simplify(pts, 0.25)
            if len(simp) >= 2:
                # Filter out tiny sub-degree specks only if 2 points & super short
                if len(simp) == 2:
                    d = math.hypot(simp[1][0] - simp[0][0], simp[1][1] - simp[0][1])
                    if d < 0.25:
                        continue
                lines.append(simp)
                total_pts += len(simp)

    out_path = os.path.join(ASSETS, "coastlines.bin")
    with open(out_path, "wb") as f:
        f.write(struct.pack("<I", len(lines)))
        for line in lines:
            f.write(struct.pack("<H", len(line)))
            for lon, lat in line:
                qlat, qlon = quantize_lat_lon(lat, lon)
                f.write(struct.pack("<hh", qlat, qlon))
    sz = os.path.getsize(out_path)
    print(f"Wrote {out_path}: {sz} bytes ({len(lines)} polylines, {total_pts} pts)")


def bake_cables():
    data = fetch_json("https://www.submarinecablemap.com/api/v3/cable/cable-geo.json")
    cables = []
    total_pts = 0
    for feat in data.get("features", []):
        props = feat.get("properties") or {}
        name = (props.get("name") or "Subsea Cable")[:40]
        geom = feat.get("geometry") or {}
        gtype = geom.get("type")
        coords = geom.get("coordinates") or []
        raw_lines = [coords] if gtype == "LineString" else (coords if gtype == "MultiLineString" else [])

        # Keep longer/major segments for clean global visualization
        kept_segs = []
        for raw in raw_lines:
            if len(raw) < 2:
                continue
            pts = [(p[0], p[1]) for p in raw]
            # Approximate span
            span = sum(
                min(360.0 - abs(pts[i + 1][0] - pts[i][0]), abs(pts[i + 1][0] - pts[i][0]))
                + abs(pts[i + 1][1] - pts[i][1])
                for i in range(len(pts) - 1)
            )
            if span < 5.0:
                continue
            simp = dp_simplify(pts, 0.8)
            if len(simp) >= 2:
                kept_segs.append(simp)
                total_pts += len(simp)
        if kept_segs:
            cables.append((name, kept_segs))

    out_path = os.path.join(ASSETS, "cables.bin")
    with open(out_path, "wb") as f:
        f.write(struct.pack("<I", len(cables)))
        for name, segs in cables:
            nb = name.encode("utf-8")[:255]
            f.write(struct.pack("<BH", len(nb), len(segs)))
            f.write(nb)
            for seg in segs:
                f.write(struct.pack("<H", len(seg)))
                for lon, lat in seg:
                    qlat, qlon = quantize_lat_lon(lat, lon)
                    f.write(struct.pack("<hh", qlat, qlon))
    sz = os.path.getsize(out_path)
    print(f"Wrote {out_path}: {sz} bytes ({len(cables)} major cables, {total_pts} pts)")


def bake_cities():
    data = fetch_json(
        "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_50m_populated_places_simple.geojson"
    )
    cities = []
    for feat in data.get("features", []):
        props = feat.get("properties") or {}
        geom = feat.get("geometry") or {}
        coords = geom.get("coordinates") or []
        if len(coords) < 2:
            continue
        lon, lat = coords[0], coords[1]
        pop = props.get("pop_max") or props.get("pop_min") or 0
        try:
            pop = float(pop)
        except Exception:
            pop = 0.0
        # Map log population to 40..255 brightness
        intensity = int(max(40, min(255, (math.log10(max(10_000.0, pop)) - 4.0) * 85.0)))
        cities.append((pop, lat, lon, intensity))

    cities.sort(key=lambda x: -x[0])
    # Keep top 1200 populated places worldwide for realistic night-side constellations
    cities = cities[:1200]

    out_path = os.path.join(ASSETS, "cities.bin")
    with open(out_path, "wb") as f:
        f.write(struct.pack("<I", len(cities)))
        for _, lat, lon, intensity in cities:
            qlat, qlon = quantize_lat_lon(lat, lon)
            f.write(struct.pack("<hhB", qlat, qlon, intensity))
    sz = os.path.getsize(out_path)
    print(f"Wrote {out_path}: {sz} bytes ({len(cities)} cities)")


if __name__ == "__main__":
    bake_landmask()
    bake_coastlines()
    bake_cables()
    bake_cities()
    print("\nAll assets baked successfully!")
