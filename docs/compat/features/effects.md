# Effects compatibility sheet

- Minecraft Java Edition reference: 1.5.2
- Catalog group: `effects`
- Status: **INCOMPLETE**. This sheet records inventory evidence and the work needed for behavioral parity; it does not claim an implemented system.

## Reference observation

Observed 20 numeric effect IDs and translation keys on client and server. Duration, amplifier, stacking, particles and gameplay effects were not tested.

### Captured numeric IDs and keys

| ID | Observed key |
|---:|---|
| 1 | `potion.moveSpeed` |
| 2 | `potion.moveSlowdown` |
| 3 | `potion.digSpeed` |
| 4 | `potion.digSlowDown` |
| 5 | `potion.damageBoost` |
| 6 | `potion.heal` |
| 7 | `potion.harm` |
| 8 | `potion.jump` |
| 9 | `potion.confusion` |
| 10 | `potion.regeneration` |
| 11 | `potion.resistance` |
| 12 | `potion.fireResistance` |
| 13 | `potion.waterBreathing` |
| 14 | `potion.invisibility` |
| 15 | `potion.blindness` |
| 16 | `potion.nightVision` |
| 17 | `potion.hunger` |
| 18 | `potion.weakness` |
| 19 | `potion.poison` |
| 20 | `potion.wither` |

These are the observed registry identifiers and keys only. The list does not
establish effect timing, duration, amplifier rules, gameplay effects, or
client/server execution details.

The local read-only census used the final verified client and server artifacts. Raw captures and internal Java symbols remain under `.agent-private/`. The public catalog contains only allowlisted identifiers and source-side presence.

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

Verify application, duration, tick order, stacking, removal, environmental interactions, particles, and save/sync behavior for every effect.
