import struct
import sys
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import texture_atlas


def rgba_png(pixel, width=16, height=16):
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
