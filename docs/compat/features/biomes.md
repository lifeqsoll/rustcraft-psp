# Biomes compatibility sheet

- Minecraft Java Edition reference: 1.5.2
- Catalog group: `biomes`
- Status: **INCOMPLETE**. This sheet records inventory evidence and the work needed for behavioral parity; it does not claim an implemented system.

## Reference observation

The read-only server census captured 23 registry entries at numeric IDs 0–22. The array slot and each entry's numeric ID matched for every row. The client census ran at the main menu and did not load this registry, so client-side parity remains unobserved. These normalized keys are labels made from the captured display names by lowercasing and replacing non-alphanumeric runs with underscores; they are not claimed as internal registry keys.

The local read-only census used the final verified client and server artifacts. Raw captures and internal Java symbols remain under `.agent-private/`. The public catalog contains only allowlisted numeric IDs, normalized labels, and source-side presence. All rows remain inventory-only; no generation or gameplay behavior has been tested.

| ID | Catalog key |
| ---: | --- |
| 0 | `ocean` |
| 1 | `plains` |
| 2 | `desert` |
| 3 | `extreme_hills` |
| 4 | `forest` |
| 5 | `taiga` |
| 6 | `swampland` |
| 7 | `river` |
| 8 | `hell` |
| 9 | `sky` |
| 10 | `frozenocean` |
| 11 | `frozenriver` |
| 12 | `ice_plains` |
| 13 | `ice_mountains` |
| 14 | `mushroomisland` |
| 15 | `mushroomislandshore` |
| 16 | `beach` |
| 17 | `deserthills` |
| 18 | `foresthills` |
| 19 | `taigahills` |
| 20 | `extreme_hills_edge` |
| 21 | `jungle` |
| 22 | `junglehills` |

## Inputs and preconditions

No gameplay inputs or preconditions were exercised by the static census. Define them from controlled reference scenarios before implementing behavior in this group.

## State and external data

The census only establishes the listed registry keys or startup count. Runtime state, external data, and valid/invalid variants remain unclassified unless stated in the observation above.

## Execution phase and side effects

No gameplay execution phase or side effect was observed. Determine the exact phase, ordering, mutation, and failure behavior with tick-controlled oracle cases.

## Failure path

Invalid IDs, unsupported variants, malformed data, missing resources, and resource-limit behavior are unresolved. Preserve unknown data safely and surface failures without silently reinterpreting them.

## Interactions

Interactions with other catalog groups are not proven by registry presence. Add explicit cross-system scenarios for every relevant interaction before marking coverage complete.

## Persistence and client synchronization

No save-tag or synchronization behavior was tested for this group. Identify persisted fields, network updates, ownership, and round-trip behavior from the reference.

## Verification plan

- Build a complete, stable requirement row for every applicable historical ID, variant, and state.
- Add parametrized host tests and controlled client/server oracle comparisons for all rows.
- Add integration cases for relevant interactions, save/reload, invalid inputs, and client/server differences.
- Record deterministic seeds, tick boundaries, expected outputs, and limitations in the private evidence manifest.

## Oracle evidence and limitations

- Registry evidence, where present, proves only the captured static table or startup count.
- No behavior tests or implementation passes are claimed.
- This sheet does not establish PSP performance or device behavior.

## Unresolved questions

Enumerate biome IDs, climate, terrain, surface rules, mobs, decoration, and generation interactions.
