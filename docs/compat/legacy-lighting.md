# Legacy 1.5.2 lighting slices

The save crate contains bounded host-side lighting helpers and original-client fixtures. They are not connected to world loading, mesh brightness, chunk edits, or Anvil writes.

`legacy_152_block_light_properties` exports the original 12-bit registry's base `lightOpacity`, `lightValue`, and opaque-cube bit for all 4096 IDs. The numeric fixture has one row per ID; 158 IDs are registered. The source is the hash-pinned local Minecraft 1.5.2 client JAR. Bytecode inspection confirmed the relevant registry arrays are indexed by ID and are read by the original world/chunk lighting paths. The table is not a claim that block shape, collision, or metadata behavior is complete.

`rebuild_legacy_height_map` reconstructs the 256 stored columns from block arrays and supplied opacities. `rebuild_legacy_column_skylight` reproduces direct vertical SkyLight samples around opaque placement/removal, glass and water. `rebuild_legacy_block_light` resets BlockLight in supplied section arrays to registry emissions, then propagates through six face-neighbors using the 1.5.2 opacity rule. The controlled Java oracle covers torch (14), glowstone and lava (15), water attenuation, an opaque blocker, and source removal. Rust matches all 2450 captured values.

The block-light helper is local to the provided chunk and sections. Callers must also update adjacent loaded chunks and resolve section allocation at boundaries. Missing intermediate sections do not carry light in this helper. Horizontal sky propagation, state/context-dependent behavior, world `LastUpdate`, region-file timestamps, runtime integration, lighting-driven rendering, and durable edit/reload remain open. These results do not complete D02, B03, or any release gate.
