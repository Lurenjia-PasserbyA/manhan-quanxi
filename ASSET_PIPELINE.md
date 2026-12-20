# Asset Pipeline Registry

This file records offline asset tools, AI Skills, generation parameters, and
how their outputs enter the asset library. Tools listed here are not part of
the runtime critical path.

## Pipeline Principles

- Offline tools generate assets deterministically where possible (seed and
  configuration recorded).
- Generated outputs are stored with metadata: source, license, hash, version,
  status.
- UGC assets follow `raw -> scanning -> approved` (client only loads approved).
- AI Skills and offline creative tools never run inside the shipped game
  runtime.

## Planned Tools (from architecture)

| Tool | Domain | Role | Enters Core? |
|---|---|---|---|
| Chirrp | Audio | Deterministic offline SFX baking to WAV | Build/tooling only |
| symbios-texture | Texture | Deterministic CPU procedural PBR textures + mipmaps | Build/tooling only |
| Rusteria | Texture | Shader-style procedural material scripts | Build/tooling only |
| ktx2-rw / basisu | Texture | KTX2 compression and runtime transcode | Runtime transcode (M2+) |
| sfx-skill, genny, earshot, vss-sound-mcp | Audio | Offline creative tools | Offline creation only |
| ShaderAgent, feather-texture-lab, dsh-pbr-material | Texture | Offline creative tools | Offline creation only |

## M1-01 Baseline

The asset-pipeline tooling crates and offline build tools are not implemented
yet. The asset baker tool skeleton is reserved at `tools/mhqs-asset-baker`.
