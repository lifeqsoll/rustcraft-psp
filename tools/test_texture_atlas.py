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


def rgb_png(pixel, width=16, height=16):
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

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        texture_atlas.PNG_SIGNATURE
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


class TextureAtlasTests(unittest.TestCase):
    def test_manifest_has_fixed_contiguous_tile_indices(self):
        tiles = texture_atlas.load_manifest()
        self.assertEqual([tile.index for tile in tiles], list(range(100)))
        self.assertEqual(len({tile.name for tile in tiles}), 100)

    def test_fluid_animation_tile_uses_first_32_by_32_frame_and_downscales(self):
        tile = texture_atlas.Tile(
            0,
            "water_flow",
            "first_frame",
            ("textures/blocks/water_flow.png",),
        )
        animated = rgba_png(
            lambda x, y: (255, 0, 0, 255) if y < 32 else (0, 0, 255, 255),
            width=32,
            height=64,
        )

        atlas = texture_atlas.build_atlas((tile,), lambda _name: animated)

        self.assertEqual(atlas[:4], bytes((255, 0, 0, 255)))
        self.assertEqual(atlas[(15 * 256 + 15) * 4 : (15 * 256 + 15) * 4 + 4], bytes((255, 0, 0, 255)))

    def test_liquid_animation_decoder_preserves_each_downscaled_frame(self):
        source = rgba_png(
            lambda x, y: (y // 32, x, y % 32, 255),
            width=32,
            height=64,
        )

        frames, dimensions, count = texture_atlas.decode_animation_frames(
            source,
            "test animation",
        )

        self.assertEqual(dimensions, (32, 64))
        self.assertEqual(count, 2)
        self.assertEqual(len(frames), 2 * texture_atlas.LIQUID_FRAME_BYTES)
        first = frames[:4]
        second = frames[texture_atlas.LIQUID_FRAME_BYTES :][:4]
        self.assertEqual(first, bytes((0, 0, 0, 255)))
        self.assertEqual(second, bytes((1, 0, 0, 255)))

    def test_rgb_fluid_animation_tile_receives_opaque_alpha(self):
        tile = texture_atlas.Tile(
            0,
            "lava_still",
            "first_frame",
            ("textures/blocks/lava.png",),
        )

        atlas = texture_atlas.build_atlas(
            (tile,), lambda _name: rgb_png((255, 64, 16), width=16, height=32)
        )

        self.assertEqual(atlas[:4], bytes((255, 64, 16, 255)))

    def test_cobblestone_resources_match_the_original_block_registry_names(self):
        tiles = texture_atlas.load_manifest()
        self.assertEqual(
            tiles[17],
            texture_atlas.Tile(
                17,
                "cobblestone",
                "copy",
                ("textures/blocks/stonebrick.png",),
            ),
        )
        self.assertEqual(
            tiles[85],
            texture_atlas.Tile(
                85,
                "mossy_cobblestone",
                "copy",
                ("textures/blocks/stoneMoss.png",),
            ),
        )

    def test_crafting_table_resources_match_the_original_face_sprites(self):
        tiles = texture_atlas.load_manifest()
        expected = (
            (86, "workbench_top", "textures/blocks/workbench_top.png"),
            (87, "workbench_front", "textures/blocks/workbench_front.png"),
            (88, "workbench_side", "textures/blocks/workbench_side.png"),
        )
        for index, name, path in expected:
            self.assertEqual(
                tiles[index],
                texture_atlas.Tile(index, name, "copy", (path,)),
            )

    def test_sponge_resource_matches_the_original_block_sprite(self):
        tiles = texture_atlas.load_manifest()
        self.assertEqual(
            tiles[89],
            texture_atlas.Tile(89, "sponge", "copy", ("textures/blocks/sponge.png",)),
        )

    def test_torch_resource_matches_the_original_block_sprite(self):
        tiles = texture_atlas.load_manifest()
        self.assertEqual(
            tiles[90],
            texture_atlas.Tile(90, "torch", "copy", ("textures/blocks/torch.png",)),
        )

    def test_pane_resources_match_the_original_block_registry_names(self):
        tiles = texture_atlas.load_manifest()
        self.assertEqual(
            tiles[91],
            texture_atlas.Tile(
                91,
                "fence_iron",
                "copy",
                ("textures/blocks/fenceIron.png",),
            ),
        )
        self.assertEqual(
            tiles[92],
            texture_atlas.Tile(
                92,
                "thin_glass_top",
                "copy",
                ("textures/blocks/thinglass_top.png",),
            ),
        )

    def test_missing_fence_textures_remain_reserved_and_ice_uses_original_sprite(self):
        tiles = texture_atlas.load_manifest()
        self.assertEqual(tiles[93], texture_atlas.Tile(93, "fence", "reserved", ()))
        self.assertEqual(
            tiles[94], texture_atlas.Tile(94, "nether_fence", "reserved", ())
        )
        self.assertEqual(
            tiles[95],
            texture_atlas.Tile(95, "ice", "copy", ("textures/blocks/ice.png",)),
        )

    def test_water_and_lava_tiles_point_to_original_152_animation_strips(self):
        tiles = texture_atlas.load_manifest()
        expected = (
            (96, "water_still", "textures/blocks/water.png"),
            (97, "water_flow", "textures/blocks/water_flow.png"),
            (98, "lava_still", "textures/blocks/lava.png"),
            (99, "lava_flow", "textures/blocks/lava_flow.png"),
        )
        for index, name, path in expected:
            self.assertEqual(tiles[index], texture_atlas.Tile(index, name, "first_frame", (path,)))

    def test_reserved_atlas_tiles_stay_blank_without_replacing_original_pixels(self):
        tiles = (
            texture_atlas.Tile(0, "reserved", "reserved", ()),
            texture_atlas.Tile(1, "ice", "copy", ("ice.png",)),
        )
        atlas = texture_atlas.build_atlas(
            tiles,
            lambda _name: rgba_png((20, 40, 60, 255)),
        )
        self.assertEqual(atlas[:4], b"\x00\x00\x00\x00")
        ice_offset = texture_atlas.TILE_SIZE * 4
        self.assertEqual(atlas[ice_offset : ice_offset + 4], bytes((20, 40, 60, 255)))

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

    def test_creative_inventory_texture_is_the_exact_original_panel_crop(self):
        source = rgba_png(
            lambda x, y: (x & 0xFF, y & 0xFF, (x + y) & 0xFF, (x ^ y) & 0xFF),
            256,
            256,
        )
        requested_entries = []

        def read_entry(name):
            requested_entries.append(name)
            return source

        pixels = texture_atlas.build_creative_inventory_texture(read_entry)

        self.assertEqual(requested_entries, ["gui/creative_inv/list_items.png"])
        self.assertEqual(len(pixels), texture_atlas.CREATIVE_INVENTORY_TEXTURE_BYTES)
        self.assertEqual(pixels[:4], bytes((0, 0, 0, 0)))
        self.assertEqual(pixels[-4:], bytes((194, 135, 73, (194 ^ 135) & 0xFF)))

    def test_creative_tabs_are_exact_original_tab_and_scroll_thumb_crops(self):
        source = rgba_png(
            lambda x, y: (x & 0xFF, y & 0xFF, (x + y) & 0xFF, (x ^ y) & 0xFF),
            256,
            256,
        )

        pixels = texture_atlas.build_creative_tabs_texture(lambda _name: source)

        self.assertEqual(len(pixels), texture_atlas.CREATIVE_TABS_TEXTURE_BYTES)
        self.assertEqual(pixels[:4], bytes((0, 0, 0, 0)))
        # Fourth tab's selected top frame is copied from source x=84,y=32.
        offset = (32 * texture_atlas.CREATIVE_TABS_TEXTURE_WIDTH + 84) * 4
        self.assertEqual(pixels[offset : offset + 4], bytes((84, 32, 116, 116)))
        # Scroll thumb starts at the source crop (232,0) and destination (112,0).
        offset = 112 * 4
        self.assertEqual(pixels[offset : offset + 4], bytes((232, 0, 232, 232)))

    def test_liquid_bundle_has_stable_frame_groups_and_metadata_timing(self):
        image_paths = {
            "textures/blocks/water.png": (16, 32),
            "textures/blocks/water_flow.png": (16, 32),
            "textures/blocks/lava.png": (16, 20),
            "textures/blocks/lava_flow.png": (16, 16),
        }
        entries = {
            path: rgba_png(
                lambda _x, y: (y // 16, 10, 20, 255),
                width=width,
                height=width * frame_count,
            )
            for path, (width, frame_count) in image_paths.items()
        }
        entries.update(
            {
                "textures/blocks/water.txt": b"0*2,1*3\n",
                "textures/blocks/water_flow.txt": b"",
                "textures/blocks/lava.txt": b"0*2,1*2,0*2\n",
                "textures/blocks/lava_flow.txt": b"1*3,0*3\n",
            }
        )

        bundle, descriptors = texture_atlas.build_liquid_animation_bundle(
            entries.__getitem__
        )

        self.assertEqual(len(bundle), texture_atlas.LIQUID_FRAME_HEADER.size + 100 * 1024)
        self.assertEqual(
            texture_atlas.LIQUID_FRAME_HEADER.unpack_from(bundle),
            (b"RCFL", 1, 16, 16, 32, 32, 20, 16, 0),
        )
        self.assertEqual(
            descriptors[0]["sequence"],
            [
                {"frame": 0, "duration_ticks": 2},
                {"frame": 1, "duration_ticks": 3},
            ],
        )
        self.assertEqual(descriptors[1]["period_ticks"], 32)
        payload_offset = texture_atlas.LIQUID_FRAME_HEADER.size
        self.assertEqual(bundle[payload_offset : payload_offset + 4], bytes((0, 10, 20, 255)))
        lava_offset = payload_offset + 64 * 1024
        self.assertEqual(bundle[lava_offset : lava_offset + 4], bytes((0, 10, 20, 255)))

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
