// SPDX-License-Identifier: Apache-2.0
//! KTX2 container encoder/decoder for RGBA8 mip chains.
//!
//! Encoding writes a standards-compliant KTX2 v2 file (magic, header, level
//! index, DFD, KVD, level data) with optional Zstandard supercompression per
//! mip level. Decoding parses the container with the `ktx2` crate, validates
//! the format, and decompresses levels back to CPU RGBA8 ("runtime transcode")
//! ready for GPU upload.

use ktx2::dfd::Block;
use ktx2::Format;

use crate::texture_synth::{mip_dimensions, TextureData};
use crate::AssetError;

const MAGIC: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];
const FORMAT_RGBA8_UNORM: u32 = 37;
const FORMAT_RGBA8_SRGB: u32 = 43;
const SUPERCOMPRESSION_NONE: u32 = 0;
const SUPERCOMPRESSION_ZSTD: u32 = 2;
const HEADER_LEN: usize = 80;
const LEVEL_INDEX_LEN: usize = 24;
/// Lowest accepted Zstandard compression level.
pub const ZSTD_LEVEL_MIN: i32 = 1;
/// Highest accepted Zstandard compression level.
pub const ZSTD_LEVEL_MAX: i32 = 22;
/// Default Zstandard level used for supercompressed KTX2 output.
pub const DEFAULT_ZSTD_LEVEL: i32 = 3;

/// Options for KTX2 encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ktx2EncodeOptions {
    /// Value written to the `KTXwriter` key/value entry.
    pub writer: String,
    /// Apply Zstandard supercompression to each mip level.
    pub zstd_supercompress: bool,
    /// Zstandard compression level (1..=22) when supercompression is enabled.
    pub zstd_level: i32,
    /// Extra key/value metadata entries.
    pub kvd: Vec<(String, String)>,
}

impl Default for Ktx2EncodeOptions {
    fn default() -> Self {
        Self {
            writer: "mhqs-asset-baker".to_string(),
            zstd_supercompress: true,
            zstd_level: DEFAULT_ZSTD_LEVEL,
            kvd: Vec::new(),
        }
    }
}

fn align_up(value: usize, align: usize) -> usize {
    value.div_ceil(align) * align
}

fn build_kvd(entries: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in entries {
        let payload_len = key.len() + 1 + value.len();
        out.extend_from_slice(&(payload_len as u32).to_le_bytes());
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        out.extend_from_slice(value.as_bytes());
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

/// Encode a texture (with its mip chain) into KTX2 bytes.
pub fn encode_ktx2(
    texture: &TextureData,
    options: &Ktx2EncodeOptions,
) -> Result<Vec<u8>, AssetError> {
    if texture.width == 0 || texture.height == 0 || texture.levels.is_empty() {
        return Err(AssetError::Ktx2(
            "texture has invalid dimensions or no levels".into(),
        ));
    }
    if options.zstd_supercompress
        && !(ZSTD_LEVEL_MIN..=ZSTD_LEVEL_MAX).contains(&options.zstd_level)
    {
        return Err(AssetError::Ktx2(format!(
            "zstd level {} is out of range {ZSTD_LEVEL_MIN}..={ZSTD_LEVEL_MAX}",
            options.zstd_level
        )));
    }
    let level_count = texture.levels.len();
    let vk_format = if texture.srgb {
        FORMAT_RGBA8_SRGB
    } else {
        FORMAT_RGBA8_UNORM
    };
    let dfd_format = if texture.srgb {
        Format::R8G8B8A8_SRGB
    } else {
        Format::R8G8B8A8_UNORM
    };
    let (basic, _type_size) = ktx2::dfd::Basic::from_format(dfd_format)
        .map_err(|err| AssetError::Ktx2(format!("failed to build DFD: {err}")))?;
    let dfd_block = Block::Basic(basic).to_vec();
    let dfd_len = 4 + dfd_block.len();

    let mut kvd_entries = Vec::with_capacity(options.kvd.len() + 2);
    kvd_entries.push(("KTXwriter".to_string(), options.writer.clone()));
    kvd_entries.extend(options.kvd.iter().cloned());
    if options.zstd_supercompress && !kvd_entries.iter().any(|(key, _)| key == "mhqs:zstd_level") {
        kvd_entries.push((
            "mhqs:zstd_level".to_string(),
            options.zstd_level.to_string(),
        ));
    }
    let kvd = build_kvd(&kvd_entries);

    // Compress levels.
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(level_count);
    for level in &texture.levels {
        if options.zstd_supercompress {
            let compressed = zstd::bulk::compress(level, options.zstd_level)
                .map_err(|err| AssetError::Zstd(err.to_string()))?;
            payloads.push(compressed);
        } else {
            payloads.push(level.clone());
        }
    }

    let dfd_offset = HEADER_LEN + LEVEL_INDEX_LEN * level_count;
    let kvd_offset = align_up(dfd_offset + dfd_len, 4);
    let data_start = align_up(kvd_offset + kvd.len(), 8);

    // Lay out level data with 8-byte alignment.
    let mut level_offsets = Vec::with_capacity(level_count);
    let mut cursor = data_start;
    for payload in &payloads {
        cursor = align_up(cursor, 8);
        level_offsets.push((cursor, payload.len()));
        cursor += payload.len();
    }
    let total_len = cursor;

    let mut out = vec![0u8; total_len];
    // Header
    out[0..12].copy_from_slice(&MAGIC);
    out[12..16].copy_from_slice(&vk_format.to_le_bytes());
    out[16..20].copy_from_slice(&1u32.to_le_bytes()); // typeSize
    out[20..24].copy_from_slice(&texture.width.to_le_bytes());
    out[24..28].copy_from_slice(&texture.height.to_le_bytes());
    out[28..32].copy_from_slice(&0u32.to_le_bytes()); // pixelDepth
    out[32..36].copy_from_slice(&0u32.to_le_bytes()); // layerCount
    out[36..40].copy_from_slice(&1u32.to_le_bytes()); // faceCount
    out[40..44].copy_from_slice(&(level_count as u32).to_le_bytes());
    let scheme = if options.zstd_supercompress {
        SUPERCOMPRESSION_ZSTD
    } else {
        SUPERCOMPRESSION_NONE
    };
    out[44..48].copy_from_slice(&scheme.to_le_bytes());
    out[48..52].copy_from_slice(&(dfd_offset as u32).to_le_bytes());
    out[52..56].copy_from_slice(&(dfd_len as u32).to_le_bytes());
    out[56..60].copy_from_slice(&(kvd_offset as u32).to_le_bytes());
    out[60..64].copy_from_slice(&(kvd.len() as u32).to_le_bytes());
    out[64..72].copy_from_slice(&0u64.to_le_bytes()); // sgdByteOffset
    out[72..80].copy_from_slice(&0u64.to_le_bytes()); // sgdByteLength

    // Level index
    for (i, (offset, length)) in level_offsets.iter().enumerate() {
        let base = HEADER_LEN + i * LEVEL_INDEX_LEN;
        out[base..base + 8].copy_from_slice(&(*offset as u64).to_le_bytes());
        out[base + 8..base + 16].copy_from_slice(&(*length as u64).to_le_bytes());
        out[base + 16..base + 24].copy_from_slice(&(texture.levels[i].len() as u64).to_le_bytes());
    }

    // DFD
    out[dfd_offset..dfd_offset + 4].copy_from_slice(&(dfd_len as u32).to_le_bytes());
    out[dfd_offset + 4..dfd_offset + dfd_len].copy_from_slice(&dfd_block);

    // KVD
    if !kvd.is_empty() {
        out[kvd_offset..kvd_offset + kvd.len()].copy_from_slice(&kvd);
    }

    // Level data
    for (i, payload) in payloads.iter().enumerate() {
        let (offset, length) = level_offsets[i];
        out[offset..offset + length].copy_from_slice(payload);
    }
    Ok(out)
}

/// Decode KTX2 bytes into an RGBA8 mip chain (decompressing Zstd levels).
pub fn decode_ktx2(bytes: &[u8]) -> Result<TextureData, AssetError> {
    let reader = ktx2::Reader::new(bytes).map_err(|err| AssetError::Ktx2(err.to_string()))?;
    let header = reader.header();
    let format = header
        .format
        .ok_or_else(|| AssetError::Ktx2("KTX2 texture has no vkFormat".into()))?;
    let srgb = match format.value() {
        FORMAT_RGBA8_UNORM => false,
        FORMAT_RGBA8_SRGB => true,
        other => {
            return Err(AssetError::Ktx2(format!(
                "unsupported vkFormat {other}; expected R8G8B8A8_UNORM(37) or R8G8B8A8_SRGB(43)"
            )));
        }
    };
    if header.pixel_width == 0 || header.pixel_height == 0 {
        return Err(AssetError::Ktx2("only 2D textures are supported".into()));
    }
    if header.face_count != 1 {
        return Err(AssetError::Ktx2(format!(
            "cubemap/array faces are not supported (faceCount={})",
            header.face_count
        )));
    }
    if header.layer_count > 1 {
        return Err(AssetError::Ktx2(format!(
            "array textures are not supported (layerCount={})",
            header.layer_count
        )));
    }
    let scheme = header
        .supercompression_scheme
        .map(|s| s.value())
        .unwrap_or(SUPERCOMPRESSION_NONE);
    if scheme != SUPERCOMPRESSION_NONE && scheme != SUPERCOMPRESSION_ZSTD {
        return Err(AssetError::Ktx2(format!(
            "unsupported supercompression scheme {scheme}"
        )));
    }
    let level_count = header.level_count.max(1);
    if header.level_count == 0 {
        return Err(AssetError::Ktx2(
            "levelCount=0 is not supported by the runtime loader".into(),
        ));
    }
    let mut levels = Vec::with_capacity(level_count as usize);
    for (index, level) in reader.levels().enumerate() {
        let (lw, lh) = mip_dimensions(header.pixel_width, header.pixel_height, index as u32);
        let expected = (lw as usize) * (lh as usize) * 4;
        let raw = match scheme {
            SUPERCOMPRESSION_ZSTD => {
                let decompressed = zstd::bulk::decompress(level.data, expected)
                    .map_err(|err| AssetError::Zstd(err.to_string()))?;
                if decompressed.len() != expected {
                    return Err(AssetError::Ktx2(format!(
                        "mip {index} decompressed to {} bytes, expected {expected}",
                        decompressed.len()
                    )));
                }
                decompressed
            }
            _ => {
                if level.data.len() != expected {
                    return Err(AssetError::Ktx2(format!(
                        "mip {index} has {} bytes, expected {expected}",
                        level.data.len()
                    )));
                }
                level.data.to_vec()
            }
        };
        levels.push(raw);
    }
    TextureData::new(header.pixel_width, header.pixel_height, srgb, levels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sha256_hex;
    use crate::texture_synth::{generate_pbr_set, SurfaceKind};

    #[test]
    fn roundtrip_with_and_without_supercompression() {
        let set = generate_pbr_set(SurfaceKind::Wood, 32, 7);
        for srgb in [true, false] {
            let texture = if srgb { &set.albedo } else { &set.normal };
            for compress in [true, false] {
                let bytes = encode_ktx2(
                    texture,
                    &Ktx2EncodeOptions {
                        writer: "test".into(),
                        zstd_supercompress: compress,
                        zstd_level: DEFAULT_ZSTD_LEVEL,
                        kvd: vec![("mhqs:map".into(), "test".into())],
                    },
                )
                .unwrap();
                let reader = ktx2::Reader::new(bytes.as_slice()).unwrap();
                let header = reader.header();
                assert_eq!(header.pixel_width, 32);
                assert_eq!(header.level_count, 6);
                assert_eq!(reader.writer(), Some("test"));
                let decoded = decode_ktx2(&bytes).unwrap();
                assert_eq!(decoded.srgb, srgb);
                assert_eq!(decoded.levels, texture.levels);
                assert_eq!(decoded.width, 32);
                assert!(reader
                    .key_value_data()
                    .any(|(k, v)| k == "mhqs:map" && v == b"test"));
                if compress {
                    assert_eq!(header.supercompression_scheme.unwrap().value(), 2);
                    // Compression should shrink the smooth normal/wood data.
                    assert!(bytes.len() < 32 * 32 * 4 * 2);
                }
            }
        }
    }

    #[test]
    fn encoded_bytes_are_deterministic() {
        let set = generate_pbr_set(SurfaceKind::Brick, 32, 42);
        let options = Ktx2EncodeOptions::default();
        let a = encode_ktx2(&set.albedo, &options).unwrap();
        let b = encode_ktx2(&set.albedo, &options).unwrap();
        assert_eq!(sha256_hex(&a), sha256_hex(&b));
    }

    #[test]
    fn corrupt_or_foreign_files_are_rejected() {
        assert!(decode_ktx2(b"not a ktx2 file").is_err());
        let set = generate_pbr_set(SurfaceKind::Metal, 16, 1);
        let mut bytes = encode_ktx2(&set.orm, &Ktx2EncodeOptions::default()).unwrap();
        // Truncating must fail parsing.
        bytes.truncate(120);
        assert!(decode_ktx2(&bytes).is_err());
    }

    #[test]
    fn mega_texture_is_smaller_with_zstd() {
        let set = generate_pbr_set(SurfaceKind::Brick, 64, 42);
        let compressed = encode_ktx2(
            &set.orm,
            &Ktx2EncodeOptions {
                zstd_supercompress: true,
                ..Default::default()
            },
        )
        .unwrap();
        let raw = encode_ktx2(
            &set.orm,
            &Ktx2EncodeOptions {
                zstd_supercompress: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(compressed.len() < raw.len());
    }

    #[test]
    fn zstd_levels_and_switching_are_recorded_and_validated() {
        let set = generate_pbr_set(SurfaceKind::Wood, 64, 42);
        let mut sizes = Vec::new();
        for level in [1, 3, 9] {
            let bytes = encode_ktx2(
                &set.orm,
                &Ktx2EncodeOptions {
                    zstd_supercompress: true,
                    zstd_level: level,
                    ..Default::default()
                },
            )
            .unwrap();
            let reader = ktx2::Reader::new(bytes.as_slice()).unwrap();
            assert_eq!(reader.header().supercompression_scheme.unwrap().value(), 2);
            let expected_level = level.to_string();
            assert!(reader
                .key_value_data()
                .any(|(k, v)| k == "mhqs:zstd_level" && v == expected_level.as_bytes()));
            assert_eq!(decode_ktx2(&bytes).unwrap().levels, set.orm.levels);
            sizes.push(bytes.len());
        }
        assert!(
            sizes[2] <= sizes[0],
            "higher zstd level should not grow the file: {sizes:?}"
        );

        // With supercompression disabled the level is ignored and not written.
        let raw = encode_ktx2(
            &set.orm,
            &Ktx2EncodeOptions {
                zstd_supercompress: false,
                zstd_level: 0,
                ..Default::default()
            },
        )
        .unwrap();
        let reader = ktx2::Reader::new(raw.as_slice()).unwrap();
        assert_eq!(
            reader
                .header()
                .supercompression_scheme
                .map(|scheme| scheme.value())
                .unwrap_or(0),
            0
        );
        assert!(!reader.key_value_data().any(|(k, _)| k == "mhqs:zstd_level"));
        assert_eq!(decode_ktx2(&raw).unwrap().levels, set.orm.levels);

        for bad in [0, -1, 23] {
            let err = encode_ktx2(
                &set.orm,
                &Ktx2EncodeOptions {
                    zstd_supercompress: true,
                    zstd_level: bad,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert!(err.to_string().contains("zstd level"), "{err}");
        }
    }
}
