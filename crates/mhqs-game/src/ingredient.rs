// SPDX-License-Identifier: Apache-2.0
//! Ingredients and their purely descriptive tags (no numeric values).

use serde::{Deserialize, Serialize};

/// Broad ingredient category used for naming and layout heuristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IngredientCategory {
    Vegetable,
    Protein,
    Aroma,
    Seasoning,
}

/// Grouping for descriptive recipe labels. Categories only organise words —
/// they never carry weights, points or comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescriptorCategory {
    Flavor,
    Texture,
    Aroma,
    Appearance,
    Occasion,
    Custom,
}

impl DescriptorCategory {
    pub const ALL: [DescriptorCategory; 6] = [
        DescriptorCategory::Flavor,
        DescriptorCategory::Texture,
        DescriptorCategory::Aroma,
        DescriptorCategory::Appearance,
        DescriptorCategory::Occasion,
        DescriptorCategory::Custom,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DescriptorCategory::Flavor => "flavor",
            DescriptorCategory::Texture => "texture",
            DescriptorCategory::Aroma => "aroma",
            DescriptorCategory::Appearance => "appearance",
            DescriptorCategory::Occasion => "occasion",
            DescriptorCategory::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DescriptorCategory::Flavor => "风味",
            DescriptorCategory::Texture => "口感",
            DescriptorCategory::Aroma => "香气",
            DescriptorCategory::Appearance => "色泽",
            DescriptorCategory::Occasion => "场合",
            DescriptorCategory::Custom => "自定",
        }
    }
}

/// One descriptive label paired with its category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorTag {
    pub label: &'static str,
    pub category: DescriptorCategory,
}

/// The ingredient roster available in the M1 kitchen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IngredientKind {
    Cabbage,
    Tofu,
    Pork,
    Chicken,
    Fish,
    Shrimp,
    Mushroom,
    BambooShoot,
    Rice,
    Egg,
    Chili,
    Scallion,
    Ginger,
    Garlic,
    SoySauce,
    StarAnise,
}

impl IngredientKind {
    pub const ALL: [IngredientKind; 16] = [
        IngredientKind::Cabbage,
        IngredientKind::Tofu,
        IngredientKind::Pork,
        IngredientKind::Chicken,
        IngredientKind::Fish,
        IngredientKind::Shrimp,
        IngredientKind::Mushroom,
        IngredientKind::BambooShoot,
        IngredientKind::Rice,
        IngredientKind::Egg,
        IngredientKind::Chili,
        IngredientKind::Scallion,
        IngredientKind::Ginger,
        IngredientKind::Garlic,
        IngredientKind::SoySauce,
        IngredientKind::StarAnise,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            IngredientKind::Cabbage => "cabbage",
            IngredientKind::Tofu => "tofu",
            IngredientKind::Pork => "pork",
            IngredientKind::Chicken => "chicken",
            IngredientKind::Fish => "fish",
            IngredientKind::Shrimp => "shrimp",
            IngredientKind::Mushroom => "mushroom",
            IngredientKind::BambooShoot => "bamboo_shoot",
            IngredientKind::Rice => "rice",
            IngredientKind::Egg => "egg",
            IngredientKind::Chili => "chili",
            IngredientKind::Scallion => "scallion",
            IngredientKind::Ginger => "ginger",
            IngredientKind::Garlic => "garlic",
            IngredientKind::SoySauce => "soy_sauce",
            IngredientKind::StarAnise => "star_anise",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    /// Display name shown in HUD and generated recipe names.
    pub fn display_name(self) -> &'static str {
        match self {
            IngredientKind::Cabbage => "白菜",
            IngredientKind::Tofu => "豆腐",
            IngredientKind::Pork => "五花肉",
            IngredientKind::Chicken => "鸡肉",
            IngredientKind::Fish => "鲈鱼",
            IngredientKind::Shrimp => "虾仁",
            IngredientKind::Mushroom => "香菇",
            IngredientKind::BambooShoot => "冬笋",
            IngredientKind::Rice => "香米",
            IngredientKind::Egg => "鸡蛋",
            IngredientKind::Chili => "辣椒",
            IngredientKind::Scallion => "小葱",
            IngredientKind::Ginger => "生姜",
            IngredientKind::Garlic => "蒜",
            IngredientKind::SoySauce => "酱油",
            IngredientKind::StarAnise => "八角",
        }
    }

    pub fn category(self) -> IngredientCategory {
        match self {
            IngredientKind::Cabbage
            | IngredientKind::Mushroom
            | IngredientKind::BambooShoot
            | IngredientKind::Chili
            | IngredientKind::Scallion
            | IngredientKind::Ginger
            | IngredientKind::Garlic => IngredientCategory::Vegetable,
            IngredientKind::Tofu
            | IngredientKind::Pork
            | IngredientKind::Chicken
            | IngredientKind::Fish
            | IngredientKind::Shrimp
            | IngredientKind::Rice
            | IngredientKind::Egg => IngredientCategory::Protein,
            IngredientKind::SoySauce | IngredientKind::StarAnise => IngredientCategory::Seasoning,
        }
    }

    /// Descriptive flavor/texture tags. These are labels only — never numbers.
    pub fn tags(self) -> &'static [&'static str] {
        match self {
            IngredientKind::Cabbage => &["清甜", "脆嫩", "爽口"],
            IngredientKind::Tofu => &["柔嫩", "豆香", "清淡"],
            IngredientKind::Pork => &["丰腴", "香浓", "油润"],
            IngredientKind::Chicken => &["鲜嫩", "醇香", "家常"],
            IngredientKind::Fish => &["鲜甜", "细嫩", "清雅"],
            IngredientKind::Shrimp => &["弹嫩", "鲜甜", "海味"],
            IngredientKind::Mushroom => &["醇厚", "山珍", "鲜香"],
            IngredientKind::BambooShoot => &["脆爽", "清鲜", "山珍"],
            IngredientKind::Rice => &["软糯", "米香", "温润"],
            IngredientKind::Egg => &["滑嫩", "蛋香", "金黄"],
            IngredientKind::Chili => &["辛香", "热烈", "开胃"],
            IngredientKind::Scallion => &["葱香", "清新", "提味"],
            IngredientKind::Ginger => &["辛暖", "去腥", "提味"],
            IngredientKind::Garlic => &["蒜香", "浓郁", "提味"],
            IngredientKind::SoySauce => &["酱香", "咸鲜", "上色"],
            IngredientKind::StarAnise => &["香料", "回甘", "醇厚"],
        }
    }

    /// Categorised descriptive labels; labels and order match [`Self::tags`].
    pub fn descriptors(self) -> &'static [DescriptorTag] {
        use DescriptorCategory::*;
        macro_rules! tag {
            ($label:literal, $category:ident) => {
                DescriptorTag {
                    label: $label,
                    category: $category,
                }
            };
        }
        match self {
            IngredientKind::Cabbage => &[
                tag!("清甜", Flavor),
                tag!("脆嫩", Texture),
                tag!("爽口", Texture),
            ],
            IngredientKind::Tofu => &[
                tag!("柔嫩", Texture),
                tag!("豆香", Aroma),
                tag!("清淡", Flavor),
            ],
            IngredientKind::Pork => &[
                tag!("丰腴", Texture),
                tag!("香浓", Aroma),
                tag!("油润", Texture),
            ],
            IngredientKind::Chicken => &[
                tag!("鲜嫩", Texture),
                tag!("醇香", Aroma),
                tag!("家常", Occasion),
            ],
            IngredientKind::Fish => &[
                tag!("鲜甜", Flavor),
                tag!("细嫩", Texture),
                tag!("清雅", Flavor),
            ],
            IngredientKind::Shrimp => &[
                tag!("弹嫩", Texture),
                tag!("鲜甜", Flavor),
                tag!("海味", Aroma),
            ],
            IngredientKind::Mushroom => &[
                tag!("醇厚", Flavor),
                tag!("山珍", Occasion),
                tag!("鲜香", Aroma),
            ],
            IngredientKind::BambooShoot => &[
                tag!("脆爽", Texture),
                tag!("清鲜", Flavor),
                tag!("山珍", Occasion),
            ],
            IngredientKind::Rice => &[
                tag!("软糯", Texture),
                tag!("米香", Aroma),
                tag!("温润", Flavor),
            ],
            IngredientKind::Egg => &[
                tag!("滑嫩", Texture),
                tag!("蛋香", Aroma),
                tag!("金黄", Appearance),
            ],
            IngredientKind::Chili => &[
                tag!("辛香", Aroma),
                tag!("热烈", Flavor),
                tag!("开胃", Flavor),
            ],
            IngredientKind::Scallion => &[
                tag!("葱香", Aroma),
                tag!("清新", Flavor),
                tag!("提味", Aroma),
            ],
            IngredientKind::Ginger => &[
                tag!("辛暖", Flavor),
                tag!("去腥", Aroma),
                tag!("提味", Aroma),
            ],
            IngredientKind::Garlic => &[
                tag!("蒜香", Aroma),
                tag!("浓郁", Flavor),
                tag!("提味", Aroma),
            ],
            IngredientKind::SoySauce => &[
                tag!("酱香", Aroma),
                tag!("咸鲜", Flavor),
                tag!("上色", Appearance),
            ],
            IngredientKind::StarAnise => &[
                tag!("香料", Aroma),
                tag!("回甘", Flavor),
                tag!("醇厚", Flavor),
            ],
        }
    }

    pub fn is_seasoning(self) -> bool {
        self.category() == IngredientCategory::Seasoning
    }

    /// Base color hint used by the client to tint ingredient meshes (sRGB).
    pub fn tint(self) -> [f32; 3] {
        match self {
            IngredientKind::Cabbage => [0.72, 0.84, 0.55],
            IngredientKind::Tofu => [0.93, 0.91, 0.82],
            IngredientKind::Pork => [0.85, 0.55, 0.52],
            IngredientKind::Chicken => [0.90, 0.78, 0.66],
            IngredientKind::Fish => [0.72, 0.80, 0.86],
            IngredientKind::Shrimp => [0.95, 0.62, 0.48],
            IngredientKind::Mushroom => [0.55, 0.42, 0.32],
            IngredientKind::BambooShoot => [0.88, 0.82, 0.58],
            IngredientKind::Rice => [0.94, 0.92, 0.84],
            IngredientKind::Egg => [0.96, 0.86, 0.55],
            IngredientKind::Chili => [0.80, 0.16, 0.12],
            IngredientKind::Scallion => [0.35, 0.66, 0.28],
            IngredientKind::Ginger => [0.84, 0.72, 0.45],
            IngredientKind::Garlic => [0.93, 0.90, 0.82],
            IngredientKind::SoySauce => [0.28, 0.15, 0.08],
            IngredientKind::StarAnise => [0.45, 0.26, 0.14],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn parse_roundtrip_and_unique_names() {
        let mut names = HashSet::new();
        for kind in IngredientKind::ALL {
            assert_eq!(IngredientKind::parse(kind.as_str()), Some(kind));
            assert!(names.insert(kind.as_str()));
            assert!(!kind.display_name().is_empty());
            assert!(!kind.tags().is_empty());
            assert!(IngredientKind::parse("nonexistent").is_none());
        }
    }

    #[test]
    fn tags_are_descriptive_without_numbers() {
        for kind in IngredientKind::ALL {
            for tag in kind.tags() {
                assert!(
                    !tag.chars().any(|c| c.is_ascii_digit()),
                    "tag {tag} has digits"
                );
                assert!(!tag.contains('分'), "tag {tag} looks numeric");
            }
        }
    }

    #[test]
    fn descriptors_match_flat_tags_and_have_categories() {
        for kind in IngredientKind::ALL {
            let descriptors = kind.descriptors();
            assert_eq!(descriptors.len(), kind.tags().len(), "{kind:?}");
            let labels: Vec<&str> = descriptors.iter().map(|d| d.label).collect();
            assert_eq!(labels, kind.tags(), "{kind:?}");
            for descriptor in descriptors {
                assert!(!descriptor.category.label().is_empty());
                assert_ne!(descriptor.category, DescriptorCategory::Custom);
            }
        }
        // Category identifiers are unique and human readable.
        let mut names = HashSet::new();
        for category in DescriptorCategory::ALL {
            assert!(names.insert(category.as_str()));
            assert!(!category.label().is_empty());
        }
    }
}
