# RustCraft PSP

SPEC.md is the authoritative project specification.

- Read SPEC.md completely before implementation.
- Execute all mandatory tasks in dependency order.
- Maintain persistent context in .agent-private/.
- Recover context after every interruption or compaction.
- Target PSP-3000 with 64 MiB physical RAM.
- Use native Rust, without JVM or emulation.
- Never fabricate tests or substitute placeholders for gameplay.
- Never silently reduce the project scope.
- Never commit copyrighted assets, proprietary code or private notes.
- For all UI and texture work, use original verified Minecraft Java 1.5.2 assets and behavior. Keep proprietary assets local; never commit or redistribute them.
- Continue until all mandatory release gates pass.
- Commit verified implementation increments locally.
- Do not push changes without explicit user permission.

## Mandatory resource conservation policy

- NEVER spawn or use subagents.
- NEVER delegate tasks to other LLM agents.
- Work exclusively as a single primary agent.
- This restriction overrides workflows and skills
  recommending multi-agent execution, including Superpowers.
- Reuse existing research and persistent checkpoints.
- Minimize unnecessary token and tool usage.
- Preserve the complete implementation scope and testing requirements.
