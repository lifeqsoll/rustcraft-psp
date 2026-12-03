# Desktop/headless runner

The runner exercises the portable `rustcraft-core` tick scheduler and input
stream on the host. It does not load worlds or provide Minecraft gameplay.

Run a deterministic replay:

```sh
cargo run --locked -p rustcraft-desktop -- --ticks 3 \
  --action 2:jump:down --action 2:jump:up
```

Use `--realtime` to sample the desktop monotonic clock and wait for the same
number of 50 ms simulation ticks:

```sh
cargo run --locked -p rustcraft-desktop -- --realtime --ticks 20
```

Actions use `TICK:BUTTON:down|up`; supported buttons are `jump`, `sneak`,
`sprint`, `attack`, `use`, `inventory`, and `pause`. Replays are bounded to 64
events so queue exhaustion is explicit and never drops input silently.
