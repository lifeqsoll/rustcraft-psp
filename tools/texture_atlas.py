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
ATLAS_COLUMNS = 16
ATLAS_ROWS = 8
ATLAS_WIDTH = TILE_SIZE * ATLAS_COLUMNS
ATLAS_HEIGHT = TILE_SIZE * ATLAS_ROWS
ATLAS_BYTES = ATLAS_WIDTH * ATLAS_HEIGHT * 4
LIQUID_FRAME_HEADER = struct.Struct("<4s8H")
LIQUID_FRAME_WIDTH = 16
LIQUID_FRAME_HEIGHT = 16
LIQUID_FRAME_BYTES = LIQUID_FRAME_WIDTH * LIQUID_FRAME_HEIGHT * 4
LIQUID_ANIMATION_SOURCES = (
    ("water_still", "textures/blocks/water.png", "textures/blocks/water.txt", 32),
    ("water_flow", "textures/blocks/water_flow.png", "textures/blocks/water_flow.txt", 32),
    ("lava_still", "textures/blocks/lava.png", "textures/blocks/lava.txt", 20),
    ("lava_flow", "textures/blocks/lava_flow.png", "textures/blocks/lava_flow.txt", 16),
)
HOTBAR_TEXTURE_WIDTH = 256
HOTBAR_TEXTURE_HEIGHT = 64
HOTBAR_TEXTURE_BYTES = HOTBAR_TEXTURE_WIDTH * HOTBAR_TEXTURE_HEIGHT * 4
CREATIVE_INVENTORY_TEXTURE_WIDTH = 195
CREATIVE_INVENTORY_TEXTURE_HEIGHT = 136
CREATIVE_INVENTORY_TEXTURE_BYTES = (
    CREATIVE_INVENTORY_TEXTURE_WIDTH * CREATIVE_INVENTORY_TEXTURE_HEIGHT * 4
)
CREATIVE_TABS_TEXTURE_WIDTH = 128
CREATIVE_TABS_TEXTURE_HEIGHT = 64
CREATIVE_TABS_TEXTURE_BYTES = (
    CREATIVE_TABS_TEXTURE_WIDTH * CREATIVE_TABS_TEXTURE_HEIGHT * 4
)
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
        if len(fields) < 3:
            raise AtlasError(f"manifest line {line_number}: expected at least three fields")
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
        if tile.recipe == "first_frame" and len(tile.arguments) != 1:
            raise AtlasError(f"{tile.name}: first_frame expects one source path")
        if tile.recipe == "reserved" and tile.arguments:
            raise AtlasError(f"{tile.name}: reserved expects no arguments")
        if tile.recipe == "tint" and len(tile.arguments) != 2:
            raise AtlasError(f"{tile.name}: tint expects a source and RGB value")
        if tile.recipe == "over" and len(tile.arguments) != 3:
            raise AtlasError(f"{tile.name}: over expects base, overlay and RGB value")
        if tile.recipe not in {"copy", "first_frame", "tint", "over", "reserved"}:
            raise AtlasError(f"{tile.name}: unsupported recipe {tile.recipe!r}")
    return tuple(tiles)


def decode_rgba_png(
    data: bytes,
    label: str,
    expected_dimensions: tuple[int, int] | None = None,
) -> bytes:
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
            if width == 0 or height == 0:
                raise AtlasError(f"{label}: invalid empty image dimensions")
            if expected_dimensions is not None and (width, height) != expected_dimensions:
                expected_width, expected_height = expected_dimensions
                raise AtlasError(
                    f"{label}: expected {expected_width}x{expected_height} texture, got {width}x{height}"
                )
            if (bit_depth, color_type, compression, filtering, interlace) not in {
                (8, 2, 0, 0, 0),
                (8, 6, 0, 0, 0),
            }:
                raise AtlasError(f"{label}: expected non-interlaced 8-bit RGB or RGBA PNG")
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
    bytes_per_pixel = 4 if color_type == 6 else 3
    row_bytes = width * bytes_per_pixel
    if len(raw) != height * (row_bytes + 1):
        raise AtlasError(f"{label}: decompressed PNG size is invalid")

    decoded = bytearray(height * row_bytes)
    input_offset = 0
    for y in range(height):
        filter_type = raw[input_offset]
        input_offset += 1
        encoded = raw[input_offset : input_offset + row_bytes]
        input_offset += row_bytes
        row_start = y * row_bytes
        for x in range(row_bytes):
            left = decoded[row_start + x - bytes_per_pixel] if x >= bytes_per_pixel else 0
            above = decoded[row_start + x - row_bytes] if y else 0
            upper_left = (
                decoded[row_start + x - row_bytes - bytes_per_pixel]
                if y and x >= bytes_per_pixel
                else 0
            )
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
            decoded[row_start + x] = (encoded[x] + predictor) & 0xFF
    if bytes_per_pixel == 4:
        return bytes(decoded)

    pixels = bytearray(height * width * 4)
    for source in range(0, len(decoded), 3):
        destination = source // 3 * 4
        pixels[destination : destination + 3] = decoded[source : source + 3]
        pixels[destination + 3] = 255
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


def decode_first_animation_frame(data: bytes, label: str) -> bytes:
    """Read the top frame of a vanilla vertical animation into one 16x16 tile."""
    if not data.startswith(PNG_SIGNATURE) or len(data) < 24:
        raise AtlasError(f"{label}: invalid animated PNG")
    width, height = struct.unpack_from(">II", data, 16)
    if width not in (TILE_SIZE, TILE_SIZE * 2) or height < width or height % width:
        raise AtlasError(f"{label}: expected vertical 16x16 or 32x32 animation frames")
    pixels = decode_rgba_png(data, label)
    if width == TILE_SIZE:
        return pixels[: TILE_SIZE * TILE_SIZE * 4]

    output = bytearray(TILE_SIZE * TILE_SIZE * 4)
    source_stride = width * 4
    for y in range(TILE_SIZE):
        for x in range(TILE_SIZE):
            source = (y * 2 * width + x * 2) * 4
            destination = (y * TILE_SIZE + x) * 4
            output[destination : destination + 4] = pixels[source : source + 4]
    return bytes(output)


def decode_animation_frames(data: bytes, label: str) -> tuple[bytes, tuple[int, int], int]:
    """Decode all vertical 16x16/32x32 frames, downscaling 32px frames like the atlas."""
    if not data.startswith(PNG_SIGNATURE) or len(data) < 24:
        raise AtlasError(f"{label}: invalid animated PNG")
    width, height = struct.unpack_from(">II", data, 16)
    if width not in (LIQUID_FRAME_WIDTH, LIQUID_FRAME_WIDTH * 2) or height < width or height % width:
        raise AtlasError(f"{label}: expected vertical 16x16 or 32x32 animation frames")
    count = height // width
    pixels = decode_rgba_png(data, label)
    frame_count = count
    output = bytearray(frame_count * LIQUID_FRAME_BYTES)
    for frame in range(frame_count):
        for y in range(LIQUID_FRAME_HEIGHT):
            for x in range(LIQUID_FRAME_WIDTH):
                source_x = x if width == LIQUID_FRAME_WIDTH else x * 2
                source_y = frame * width + (y if width == LIQUID_FRAME_WIDTH else y * 2)
                source = (source_y * width + source_x) * 4
                destination = (frame * LIQUID_FRAME_WIDTH * LIQUID_FRAME_HEIGHT + y * LIQUID_FRAME_WIDTH + x) * 4
                output[destination : destination + 4] = pixels[source : source + 4]
    return bytes(output), (width, height), frame_count


def parse_animation_sequence(data: bytes, label: str, frame_count: int) -> tuple[tuple[int, int], ...]:
    """Parse the 1.5.2 comma-separated frame index and optional *duration format."""
    try:
        text = data.decode("ascii")
    except UnicodeDecodeError as error:
        raise AtlasError(f"{label}: animation metadata must be ASCII") from error
    sequence = []
    try:
        for line in text.splitlines():
            line = line.strip()
            if not line:
                continue
            for entry in line.split(","):
                entry = entry.strip()
                if "*" in entry:
                    frame_text, duration_text = entry.split("*", 1)
                    frame, duration = int(frame_text), int(duration_text)
                else:
                    frame, duration = int(entry), 1
                if not 0 <= frame < frame_count or duration <= 0:
                    raise ValueError
                sequence.append((frame, duration))
    except ValueError as error:
        raise AtlasError(f"{label}: invalid animation frame or duration") from error
    if not sequence:
        sequence.extend((frame, 1) for frame in range(frame_count))
    return tuple(sequence)


def build_liquid_animation_bundle(read_entry):
    """Pack the 100 unique liquid frames and export their exact 1.5.2 tick sequences."""
    frame_groups = []
    animation_descriptors = []
    for name, image_path, metadata_path, expected_count in LIQUID_ANIMATION_SOURCES:
        try:
            image = read_entry(image_path)
            metadata = read_entry(metadata_path)
        except KeyError as error:
            raise AtlasError(f"{name}: missing original animation resource {error.args[0]}") from error
        frames, dimensions, frame_count = decode_animation_frames(image, name)
        if frame_count != expected_count:
            raise AtlasError(f"{name}: expected {expected_count} frames, found {frame_count}")
        sequence = parse_animation_sequence(metadata, metadata_path, frame_count)
        frame_groups.append(frames)
        animation_descriptors.append(
            {
                "name": name,
                "source": image_path,
                "metadata": metadata_path,
                "dimensions": list(dimensions),
                "frame_count": frame_count,
                "sequence": [
                    {"frame": frame, "duration_ticks": duration}
                    for frame, duration in sequence
                ],
                "period_ticks": sum(duration for _, duration in sequence),
            }
        )

    header = LIQUID_FRAME_HEADER.pack(
        b"RCFL",
        1,
        LIQUID_FRAME_WIDTH,
        LIQUID_FRAME_HEIGHT,
        *(group["frame_count"] for group in animation_descriptors),
        0,
    )
    bundle = header + b"".join(frame_groups)
    expected_bytes = LIQUID_FRAME_HEADER.size + 100 * LIQUID_FRAME_BYTES
    if len(bundle) != expected_bytes:
        raise AtlasError(f"liquid frame bundle length {len(bundle)} does not equal {expected_bytes}")
    return bundle, animation_descriptors


def build_hotbar_texture(read_entry) -> bytes:
    gui_pixels = decode_rgba_png(
        read_entry("gui/gui.png"),
        "gui/gui.png",
        expected_dimensions=(256, 256),
    )
    return gui_pixels[:HOTBAR_TEXTURE_BYTES]


def build_creative_inventory_texture(read_entry) -> bytes:
    pixels = decode_rgba_png(
        read_entry("gui/creative_inv/list_items.png"),
        "gui/creative_inv/list_items.png",
        expected_dimensions=(256, 256),
    )
    source_stride = 256 * 4
    row_bytes = CREATIVE_INVENTORY_TEXTURE_WIDTH * 4
    cropped = bytearray(CREATIVE_INVENTORY_TEXTURE_BYTES)
    for row in range(CREATIVE_INVENTORY_TEXTURE_HEIGHT):
        source = row * source_stride
        destination = row * row_bytes
        cropped[destination : destination + row_bytes] = pixels[
            source : source + row_bytes
        ]
    return bytes(cropped)


def build_creative_tabs_texture(read_entry) -> bytes:
    """Pack four original top-tab states and the original scrollbar thumb."""
    pixels = decode_rgba_png(
        read_entry("gui/allitems.png"),
        "gui/allitems.png",
        expected_dimensions=(256, 256),
    )
    output = bytearray(CREATIVE_TABS_TEXTURE_BYTES)
    source_stride = 256 * 4
    destination_stride = CREATIVE_TABS_TEXTURE_WIDTH * 4
    tab_width = 28
    tab_height = 32
    for tab in range(4):
        for state in range(2):
            source_x = tab * tab_width
            source_y = state * tab_height
            destination_x = tab * tab_width
            destination_y = state * tab_height
            for row in range(tab_height):
                source = (source_y + row) * source_stride + source_x * 4
                destination = (destination_y + row) * destination_stride + destination_x * 4
                byte_count = tab_width * 4
                output[destination : destination + byte_count] = pixels[
                    source : source + byte_count
                ]

    # The vanilla creative list thumb is the 12x15 sprite at x=232, y=0.
    thumb_width = 12
    thumb_height = 15
    for row in range(thumb_height):
        source = row * source_stride + 232 * 4
        destination = row * destination_stride + 112 * 4
        output[destination : destination + thumb_width * 4] = pixels[
            source : source + thumb_width * 4
        ]
    return bytes(output)


def build_atlas(tiles: tuple[Tile, ...], read_entry) -> bytes:
    atlas = bytearray(ATLAS_BYTES)
    for tile in tiles:
        try:
            if tile.recipe == "reserved":
                continue
            if tile.recipe == "copy":
                pixels = decode_rgba_png(
                    read_entry(tile.arguments[0]),
                    tile.name,
                    expected_dimensions=(TILE_SIZE, TILE_SIZE),
                )
            elif tile.recipe == "first_frame":
                pixels = decode_first_animation_frame(read_entry(tile.arguments[0]), tile.name)
            elif tile.recipe == "tint":
                pixels = apply_tint(
                    decode_rgba_png(
                        read_entry(tile.arguments[0]),
                        tile.name,
                        expected_dimensions=(TILE_SIZE, TILE_SIZE),
                    ),
                    tile.arguments[1],
                )
            else:
                base = decode_rgba_png(
                    read_entry(tile.arguments[0]),
                    tile.name + " base",
                    expected_dimensions=(TILE_SIZE, TILE_SIZE),
                )
                overlay = decode_rgba_png(
                    read_entry(tile.arguments[1]),
                    tile.name + " overlay",
                    expected_dimensions=(TILE_SIZE, TILE_SIZE),
                )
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


def write_private(output: Path, pixels: bytes, jar_sha: str, report: dict) -> Path:
    output = output.resolve()
    private_root = (ROOT / ".agent-private").resolve()
    if output != private_root and private_root not in output.parents:
        raise AtlasError("texture output must stay inside .agent-private/")
    output.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix="texture-", dir=output.parent)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(pixels)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, output)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)
    full_report = {
        "schema": 1,
        "source_jar_sha256": jar_sha,
        **report,
        "sha256": hashlib.sha256(pixels).hexdigest(),
        "bytes": len(pixels),
    }
    output.with_suffix(output.suffix + ".json").write_text(
        json.dumps(full_report, indent=2) + "\n", encoding="utf-8"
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
    parser.add_argument(
        "--hotbar-output",
        type=Path,
        default=ROOT / ".agent-private/staging/texture-atlas/hotbar.rgba",
    )
    parser.add_argument(
        "--inventory-output",
        type=Path,
        default=ROOT / ".agent-private/staging/texture-atlas/creative-inventory.rgba",
    )
    parser.add_argument(
        "--tabs-output",
        type=Path,
        default=ROOT / ".agent-private/staging/texture-atlas/creative-tabs.rgba",
    )
    parser.add_argument(
        "--liquid-frames-output",
        type=Path,
        default=ROOT / ".agent-private/staging/texture-atlas/liquid-frames.rgba",
    )
    arguments = parser.parse_args(argv)
    try:
        manifest = load_manifest()
        archive, jar_sha = jar_reader(arguments.jar)
        with archive:
            pixels = build_atlas(manifest, archive.read)
            hotbar_pixels = build_hotbar_texture(archive.read)
            inventory_pixels = build_creative_inventory_texture(archive.read)
            tabs_pixels = build_creative_tabs_texture(archive.read)
            liquid_frames, liquid_animations = build_liquid_animation_bundle(archive.read)
        output = write_private(
            arguments.output,
            pixels,
            jar_sha,
            {
                "manifest": str(MANIFEST.relative_to(ROOT)),
                "dimensions": [ATLAS_WIDTH, ATLAS_HEIGHT],
                "format": "RGBA8888",
                "tile_count": len(manifest),
            },
        )
        hotbar_output = write_private(
            arguments.hotbar_output,
            hotbar_pixels,
            jar_sha,
            {
                "source_entry": "gui/gui.png",
                "crop_origin": [0, 0],
                "dimensions": [HOTBAR_TEXTURE_WIDTH, HOTBAR_TEXTURE_HEIGHT],
                "format": "RGBA8888",
                "purpose": "original 1.5.2 hotbar and selected-slot sprites",
            },
        )
        inventory_output = write_private(
            arguments.inventory_output,
            inventory_pixels,
            jar_sha,
            {
                "source_entry": "gui/creative_inv/list_items.png",
                "crop_origin": [0, 0],
                "dimensions": [
                    CREATIVE_INVENTORY_TEXTURE_WIDTH,
                    CREATIVE_INVENTORY_TEXTURE_HEIGHT,
                ],
                "format": "RGBA8888",
                "purpose": "original 1.5.2 Creative inventory panel pixels",
            },
        )
        tabs_output = write_private(
            arguments.tabs_output,
            tabs_pixels,
            jar_sha,
            {
                "source_entry": "gui/allitems.png",
                "tab_source_rectangles": [[0, 0, 112, 32], [0, 32, 112, 32]],
                "scrollbar_thumb_source_rectangle": [232, 0, 12, 15],
                "dimensions": [CREATIVE_TABS_TEXTURE_WIDTH, CREATIVE_TABS_TEXTURE_HEIGHT],
                "format": "RGBA8888",
                "purpose": "original 1.5.2 Creative tab frames and list thumb",
            },
        )
        liquid_frames_output = write_private(
            arguments.liquid_frames_output,
            liquid_frames,
            jar_sha,
            {
                "format": "RCFL RGBA8888",
                "header_bytes": LIQUID_FRAME_HEADER.size,
                "frame_dimensions": [LIQUID_FRAME_WIDTH, LIQUID_FRAME_HEIGHT],
                "animation_groups": liquid_animations,
                "purpose": "private runtime source frames and tick timelines for original 1.5.2 water/lava",
            },
        )
    except (AtlasError, OSError, zipfile.BadZipFile, zlib.error) as error:
        print(f"texture atlas: {error}", file=sys.stderr)
        return 1
    print(f"atlas={output} bytes={len(pixels)} sha256={hashlib.sha256(pixels).hexdigest()}")
    print(
        f"hotbar={hotbar_output} bytes={len(hotbar_pixels)} "
        f"sha256={hashlib.sha256(hotbar_pixels).hexdigest()}"
    )
    print(
        f"inventory={inventory_output} bytes={len(inventory_pixels)} "
        f"sha256={hashlib.sha256(inventory_pixels).hexdigest()}"
    )
    print(
        f"tabs={tabs_output} bytes={len(tabs_pixels)} "
        f"sha256={hashlib.sha256(tabs_pixels).hexdigest()}"
    )
    print(
        f"liquid_frames={liquid_frames_output} bytes={len(liquid_frames)} "
        f"sha256={hashlib.sha256(liquid_frames).hexdigest()}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
