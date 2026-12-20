# Agent Interface

The engine exposes a local/CI-only agent interface so coding agents can run
scenes headlessly, inspect structured state, capture screenshots, and verify
deterministic replay hashes.

## Constraints

- Transport: MCP server over stdio.
- Scope: local development and CI only; never exposed to production clients.
- No AI Skill or offline creative tool enters the runtime critical path.
- Agent outputs are observation/verification data; they must not introduce
  scoring, ranking, settlement, or ending systems.

## Planned MCP Tools

| Tool | Purpose |
|---|---|
| `scene_run` | Run a scene headlessly for a bounded number of ticks |
| `screenshot` | Capture an offscreen wgpu frame to an image file |
| `assert_entity` | Assert entity/component state at a given tick |
| `assert_screen_nonblank` | Assert screenshot is non-empty / matches baseline |
| `audio_describe` | Describe audio events, loudness, peaks, pitch, stereo width, spectrum |
| `replay_hash` | Return deterministic replay hash for a given input script |

## M1-01 Baseline

The `mhqs-mcp` crate currently contains only a placeholder binary. Tool
schemas and implementations are scheduled for M1-17.
