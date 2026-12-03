#!/usr/bin/env python3
"""Pack the verified local 1.5.2 block PNGs into a private RGBA atlas."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import sys
import tempfile
import zipfile
import zlib
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "assets/texture-atlas/manifest.tsv"
EXPECTED_JAR_SHA256 = "dc0fa48951f61c12eafede5e46e248aa86ab86d1e4c28cd880c1d9c348ec44d6"
TILE_SIZE = 16
ATLAS_COLUMNS = 8
ATLAS_ROWS = 8
ATLAS_WIDTH = TILE_SIZE * ATLAS_COLUMNS
ATLAS_HEIGHT = TILE_SIZE * ATLAS_ROWS
ATLAS_BYTES = ATLAS_WIDTH * ATLAS_HEIGHT * 4
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


class AtlasError(ValueError):
    pass


@dataclass(frozen=True)
class Tile:
    index: int
    name: str
    recipe: str
    arguments: tuple[str, ...]


def load_manifest(path: Path = MANIFEST) -> tuple[Tile, ...]:
    tiles = []
    for line_number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        fields = line.split("\t")
        if len(fields) < 4:
            raise AtlasError(f"manifest line {line_number}: expected at least four fields")
        try:
            index = int(fields[0], 10)
        except ValueError as error:
            raise AtlasError(f"manifest line {line_number}: invalid tile index") from error
        tiles.append(Tile(index, fields[1], fields[2], tuple(fields[3:])))

    if not tiles or len(tiles) > ATLAS_COLUMNS * ATLAS_ROWS:
        raise AtlasError("manifest tile count does not fit the atlas")
    if [tile.index for tile in tiles] != list(range(len(tiles))):
        raise AtlasError("manifest tile indices must be contiguous and start at zero")
    if len({tile.name for tile in tiles}) != len(tiles):
        raise AtlasError("manifest tile names must be unique")
    for tile in tiles:
        if tile.recipe == "copy" and len(tile.arguments) != 1:
            raise AtlasError(f"{tile.name}: copy expects one source path")
        if tile.recipe == "tint" and len(tile.arguments) != 2:
            raise AtlasError(f"{tile.name}: tint expects a source and RGB value")
        if tile.recipe == "over" and len(tile.arguments) != 3:
            raise AtlasError(f"{tile.name}: over expects base, overlay and RGB value")
        if tile.recipe not in {"copy", "tint", "over"}:
            raise AtlasError(f"{tile.name}: unsupported recipe {tile.recipe!r}")
    return tuple(tiles)


def decode_rgba_png(data: bytes, label: str) -> bytes:
    if not data.startswith(PNG_SIGNATURE):
        raise AtlasError(f"{label}: invalid PNG signature")
    offset = len(PNG_SIGNATURE)
    width = height = bit_depth = color_type = None
    compressed = bytearray()
    saw_end = False
    while offset + 12 <= len(data):
        length = struct.unpack_from(">I", data, offset)[0]
        end = offset + 12 + length
        if end > len(data):
            raise AtlasError(f"{label}: truncated PNG chunk")
        kind = data[offset + 4 : offset + 8]
        payload = data[offset + 8 : offset + 8 + length]
        expected_crc = struct.unpack_from(">I", data, offset + 8 + length)[0]
        actual_crc = zlib.crc32(payload, zlib.crc32(kind)) & 0xFFFFFFFF
        if expected_crc != actual_crc:
            raise AtlasError(f"{label}: bad PNG {kind.decode('ascii', 'replace')} CRC")
        if kind == b"IHDR":
            if width is not None or length != 13:
                raise AtlasError(f"{label}: invalid IHDR")
            width, height, bit_depth, color_type, compression, filtering, interlace = struct.unpack(
                ">IIBBBBB", payload
            )
            if (width, height) != (TILE_SIZE, TILE_SIZE):
                raise AtlasError(f"{label}: expected 16x16 texture, got {width}x{height}")
            if (bit_depth, color_type, compression, filtering, interlace) != (8, 6, 0, 0, 0):
                raise AtlasError(f"{label}: expected non-interlaced 8-bit RGBA PNG")
        elif kind == b"IDAT":
            compressed.extend(payload)
        elif kind == b"IEND":
            saw_end = True
            offset = end
            break
        offset = end

    if width is None or not saw_end or offset != len(data):
        raise AtlasError(f"{label}: incomplete PNG")
    raw = zlib.decompress(compressed)
    row_bytes = TILE_SIZE * 4
    if len(raw) != TILE_SIZE * (row_bytes + 1):
        raise AtlasError(f"{label}: decompressed PNG size is invalid")

    pixels = bytearray(TILE_SIZE * row_bytes)
    input_offset = 0
    for y in range(TILE_SIZE):
        filter_type = raw[input_offset]
        input_offset += 1
        encoded = raw[input_offset : input_offset + row_bytes]
        input_offset += row_bytes
        row_start = y * row_bytes
        for x in range(row_bytes):
            left = pixels[row_start + x - 4] if x >= 4 else 0
            above = pixels[row_start + x - row_bytes] if y else 0
            upper_left = pixels[row_start + x - row_bytes - 4] if y and x >= 4 else 0
            if filter_type == 0:
                predictor = 0
            elif filter_type == 1:
                predictor = left
            elif filter_type == 2:
                predictor = above
            elif filter_type == 3:
                predictor = (left + above) // 2
            elif filter_type == 4:
                p = left + above - upper_left
                pa, pb, pc = abs(p - left), abs(p - above), abs(p - upper_left)
                predictor = left if pa <= pb and pa <= pc else above if pb <= pc else upper_left
            else:
                raise AtlasError(f"{label}: unsupported PNG filter {filter_type}")
            pixels[row_start + x] = (encoded[x] + predictor) & 0xFF
    return bytes(pixels)


def apply_tint(pixels: bytes, rgb_hex: str) -> bytes:
    tint = bytes.fromhex(rgb_hex)
    if len(tint) != 3 or len(pixels) != TILE_SIZE * TILE_SIZE * 4:
        raise AtlasError("invalid tint input")
    result = bytearray(pixels)
    for offset in range(0, len(result), 4):
        for channel in range(3):
            result[offset + channel] = (result[offset + channel] * tint[channel] + 127) // 255
    return bytes(result)


def composite_overlay(base: bytes, overlay: bytes, rgb_hex: str) -> bytes:
    tint = bytes.fromhex(rgb_hex)
    if len(tint) != 3 or len(base) != len(overlay) or len(base) != TILE_SIZE * TILE_SIZE * 4:
        raise AtlasError("invalid grass composite input")
    result = bytearray(base)
    for offset in range(0, len(result), 4):
        alpha = overlay[offset + 3]
        if not alpha:
            continue
        for channel in range(3):
            foreground = tint[channel]
            result[offset + channel] = (foreground * alpha + result[offset + channel] * (255 - alpha) + 127) // 255
        result[offset + 3] = min(255, alpha + (result[offset + 3] * (255 - alpha) + 127) // 255)
    return bytes(result)


def build_atlas(tiles: tuple[Tile, ...], read_entry) -> bytes:
    atlas = bytearray(ATLAS_BYTES)
    for tile in tiles:
        try:
            if tile.recipe == "copy":
                pixels = decode_rgba_png(read_entry(tile.arguments[0]), tile.name)
            elif tile.recipe == "tint":
                pixels = apply_tint(decode_rgba_png(read_entry(tile.arguments[0]), tile.name), tile.arguments[1])
            else:
                base = decode_rgba_png(read_entry(tile.arguments[0]), tile.name + " base")
                overlay = decode_rgba_png(read_entry(tile.arguments[1]), tile.name + " overlay")
                pixels = composite_overlay(base, overlay, tile.arguments[2])
        except KeyError as error:
            raise AtlasError(f"{tile.name}: missing original texture {error.args[0]}") from error
        x = (tile.index % ATLAS_COLUMNS) * TILE_SIZE
        y = (tile.index // ATLAS_COLUMNS) * TILE_SIZE
        row_bytes = TILE_SIZE * 4
        for row in range(TILE_SIZE):
            source = row * row_bytes
            destination = ((y + row) * ATLAS_WIDTH + x) * 4
            atlas[destination : destination + row_bytes] = pixels[source : source + row_bytes]
    return bytes(atlas)


def jar_reader(jar_path: Path):
    digest = hashlib.sha256(jar_path.read_bytes()).hexdigest()
    if digest != EXPECTED_JAR_SHA256:
        raise AtlasError(f"client JAR SHA-256 mismatch: {digest}")
    archive = zipfile.ZipFile(jar_path)
    return archive, digest


def write_private(output: Path, pixels: bytes, jar_sha: str, manifest: tuple[Tile, ...]) -> Path:
    output = output.resolve()
    private_root = (ROOT / ".agent-private").resolve()
    if output != private_root and private_root not in output.parents:
        raise AtlasError("atlas output must stay inside .agent-private/")
    if len(pixels) != ATLAS_BYTES:
        raise AtlasError("atlas byte count does not match fixed dimensions")
    output.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix="atlas-", dir=output.parent)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(pixels)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, output)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)
    report = {
        "schema": 1,
        "source_jar_sha256": jar_sha,
        "manifest": str(MANIFEST.relative_to(ROOT)),
        "dimensions": [ATLAS_WIDTH, ATLAS_HEIGHT],
        "format": "RGBA8888",
        "tile_count": len(manifest),
        "atlas_sha256": hashlib.sha256(pixels).hexdigest(),
        "atlas_bytes": len(pixels),
    }
    output.with_suffix(output.suffix + ".json").write_text(
        json.dumps(report, indent=2) + "\n", encoding="utf-8"
    )
    return output


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jar", type=Path, default=ROOT / ".agent-private/original/1.5.2/client.jar")
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT / ".agent-private/staging/texture-atlas/atlas.rgba",
    )
    arguments = parser.parse_args(argv)
    try:
        manifest = load_manifest()
        archive, jar_sha = jar_reader(arguments.jar)
        with archive:
            pixels = build_atlas(manifest, archive.read)
        output = write_private(arguments.output, pixels, jar_sha, manifest)
    except (AtlasError, OSError, zipfile.BadZipFile, zlib.error) as error:
        print(f"texture atlas: {error}", file=sys.stderr)
        return 1
    print(f"atlas={output} bytes={len(pixels)} sha256={hashlib.sha256(pixels).hexdigest()}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
