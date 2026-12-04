import struct
import sys
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import texture_atlas


def rgba_png(pixel, width=16, height=16):
    if callable(pixel):
        raw = b"".join(
            b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(width))
            for y in range(height)
        )
    else:
        row = b"\x00" + bytes(pixel) * width
        raw = row * height

    def chunk(kind, payload):
        return (
            struct.pack(">I", len(payload))
            + kind
            + payload
            + struct.pack(">I", zlib.crc32(payload, zlib.crc32(kind)) & 0xFFFFFFFF)
        )

    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        texture_atlas.PNG_SIGNATURE
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


class TextureAtlasTests(unittest.TestCase):
    def test_manifest_has_fixed_contiguous_tile_indices(self):
        tiles = texture_atlas.load_manifest()
        self.assertEqual([tile.index for tile in tiles], list(range(36)))
        self.assertEqual(len({tile.name for tile in tiles}), 36)

    def test_missing_original_texture_is_an_error(self):
        tile = texture_atlas.Tile(0, "missing", "copy", ("textures/blocks/missing.png",))
        with self.assertRaisesRegex(texture_atlas.AtlasError, "missing original texture"):
            texture_atlas.build_atlas((tile,), lambda _name: (_ for _ in ()).throw(KeyError("missing.png")))

    def test_wrong_texture_dimensions_are_rejected(self):
        tile = texture_atlas.Tile(0, "small", "copy", ("small.png",))
        with self.assertRaisesRegex(texture_atlas.AtlasError, "expected 16x16"):
            texture_atlas.build_atlas((tile,), lambda _name: rgba_png((1, 2, 3, 255), 8, 8))

    def test_original_gui_texture_decoder_accepts_256_by_256_images(self):
        source = rgba_png((12, 34, 56, 78), 256, 256)

        decoded = texture_atlas.decode_rgba_png(source, "gui/gui.png")

        self.assertEqual(len(decoded), 256 * 256 * 4)
        self.assertEqual(decoded[:4], bytes((12, 34, 56, 78)))
        self.assertEqual(decoded[-4:], bytes((12, 34, 56, 78)))

    def test_hotbar_texture_is_the_exact_top_256_by_64_gui_crop(self):
        source = rgba_png(
            lambda x, y: (x & 0xFF, y & 0xFF, (x + y) & 0xFF, 255),
            256,
            256,
        )
        requested_entries = []

        def read_entry(name):
            requested_entries.append(name)
            return source

        pixels = texture_atlas.build_hotbar_texture(read_entry)

        self.assertEqual(requested_entries, ["gui/gui.png"])
        self.assertEqual(len(pixels), texture_atlas.HOTBAR_TEXTURE_BYTES)
        self.assertEqual(pixels[:4], bytes((0, 0, 0, 255)))
        self.assertEqual(pixels[-4:], bytes((255, 63, 62, 255)))

    def test_atlas_output_is_deterministic_and_tiles_are_in_manifest_order(self):
        tiles = (
            texture_atlas.Tile(0, "red", "copy", ("red.png",)),
            texture_atlas.Tile(1, "green", "copy", ("green.png",)),
        )
        source = {"red.png": rgba_png((255, 0, 0, 255)), "green.png": rgba_png((0, 255, 0, 255))}
        first = texture_atlas.build_atlas(tiles, source.__getitem__)
        second = texture_atlas.build_atlas(tiles, source.__getitem__)
        self.assertEqual(first, second)
        self.assertEqual(len(first), texture_atlas.ATLAS_BYTES)
        self.assertEqual(first[:4], b"\xff\x00\x00\xff")
        self.assertEqual(first[texture_atlas.TILE_SIZE * 4 : texture_atlas.TILE_SIZE * 4 + 4], b"\x00\xff\x00\xff")


if __name__ == "__main__":
    unittest.main()
