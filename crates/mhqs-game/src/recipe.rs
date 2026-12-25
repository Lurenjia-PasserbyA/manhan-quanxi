// SPDX-License-Identifier: Apache-2.0
//! Deterministic recipe combination from ingredients with descriptive tags.
//!
//! Recipes describe flavor and texture in words only: there are no scores,
//! ratings, rarity tiers, completion percentages or numeric bonuses anywhere.

use serde::{Deserialize, Serialize};

use crate::ingredient::{DescriptorCategory, IngredientKind};

pub const MAX_RECIPE_INGREDIENTS: usize = 4;
pub const MAX_BLUEPRINT_TAGS: usize = 6;
pub const MAX_TAG_CHARS: usize = 8;

/// Words that must never appear in player-authored recipe labels: they imply
/// scoring, ranking, rarity, completion or numeric bonuses.
const FORBIDDEN_TAG_FRAGMENTS: &[&str] = &[
    "分",
    "星",
    "级",
    "评",
    "榜",
    "排名",
    "最佳",
    "第一",
    "加成",
    "完成度",
    "贡献",
    "概率",
    "奖励",
    "胜",
    "赢",
    "数值",
];

/// Ordered steps of the M1 cooking loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CookingStep {
    Pick,
    Chop,
    Wok,
    Plate,
    Serve,
}

impl CookingStep {
    pub const ALL: [CookingStep; 5] = [
        CookingStep::Pick,
        CookingStep::Chop,
        CookingStep::Wok,
        CookingStep::Plate,
        CookingStep::Serve,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CookingStep::Pick => "取料",
            CookingStep::Chop => "切配",
            CookingStep::Wok => "烹制",
            CookingStep::Plate => "装盘",
            CookingStep::Serve => "上菜",
        }
    }
}

/// Descriptive cooking style determined by the ingredient combination. Styles
/// shape the dish name and add one flavor/texture label; they carry no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CookingStyle {
    Stew,
    Braise,
    Steam,
    StirFry,
    Rice,
}

impl CookingStyle {
    pub const ALL: [CookingStyle; 5] = [
        CookingStyle::Stew,
        CookingStyle::Braise,
        CookingStyle::Steam,
        CookingStyle::StirFry,
        CookingStyle::Rice,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CookingStyle::Stew => "stew",
            CookingStyle::Braise => "braise",
            CookingStyle::Steam => "steam",
            CookingStyle::StirFry => "stir_fry",
            CookingStyle::Rice => "rice",
        }
    }

    /// Part of the generated dish name, e.g. `清炖`.
    pub fn label(self) -> &'static str {
        match self {
            CookingStyle::Stew => "清炖",
            CookingStyle::Braise => "红烧",
            CookingStyle::Steam => "清蒸",
            CookingStyle::StirFry => "小炒",
            CookingStyle::Rice => "烩饭",
        }
    }

    /// The descriptive label contributed by this style and its category.
    pub fn descriptor(self) -> (&'static str, DescriptorCategory) {
        match self {
            CookingStyle::Stew => ("清爽", DescriptorCategory::Flavor),
            CookingStyle::Braise => ("浓香", DescriptorCategory::Aroma),
            CookingStyle::Steam => ("鲜嫩", DescriptorCategory::Texture),
            CookingStyle::StirFry => ("镬气", DescriptorCategory::Aroma),
            CookingStyle::Rice => ("温润", DescriptorCategory::Flavor),
        }
    }
}

/// Descriptive labels of one category (flavor, texture, aroma, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeTagGroup {
    pub category: DescriptorCategory,
    pub tags: Vec<String>,
}

/// A generated recipe: combination name, ingredients and descriptive tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    /// Stable identifier derived from the canonical ingredient set.
    pub id: String,
    /// Descriptive dish name, e.g. `白菜豆腐清炖`.
    pub name: String,
    /// Descriptive style that produced the dish name and style label.
    pub style: CookingStyle,
    /// Ingredients in the order provided by the chef.
    pub ingredients: Vec<IngredientKind>,
    /// Unique descriptive flavor/texture labels.
    pub tags: Vec<String>,
    /// The same labels grouped by category (flavor/texture/aroma/...).
    pub tag_groups: Vec<RecipeTagGroup>,
    /// One-line description with no numeric values.
    pub description: String,
    pub steps: Vec<CookingStep>,
}

impl Recipe {
    /// Labels belonging to `category`, in insertion order.
    pub fn tags_in(&self, category: DescriptorCategory) -> Vec<&str> {
        self.tag_groups
            .iter()
            .find(|group| group.category == category)
            .map(|group| group.tags.iter().map(String::as_str).collect())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecipeError {
    #[error("菜谱至少需要一种食材")]
    Empty,
    #[error("一次最多组合 {MAX_RECIPE_INGREDIENTS} 种食材，当前为 {count} 种")]
    TooMany { count: usize },
    #[error("食材「{}」重复了", .0.display_name())]
    Duplicate(IngredientKind),
    #[error("菜名不能为空且不超过 {max} 个字符")]
    InvalidTitle { max: usize },
    #[error("备注不能超过 {max} 个字符")]
    NoteTooLong { max: usize },
    #[error("菜谱标签最多 {max} 个，当前为 {count} 个")]
    TooManyTags { max: usize, count: usize },
    #[error("菜谱标签「{tag}」不合法：{reason}")]
    InvalidTag { tag: String, reason: String },
}

fn style_for(ingredients: &[IngredientKind]) -> CookingStyle {
    let has = |k: IngredientKind| ingredients.contains(&k);
    if has(IngredientKind::SoySauce) {
        CookingStyle::Braise
    } else if has(IngredientKind::Fish) || has(IngredientKind::Shrimp) {
        CookingStyle::Steam
    } else if has(IngredientKind::Rice) {
        CookingStyle::Rice
    } else if has(IngredientKind::Chili) {
        CookingStyle::StirFry
    } else {
        CookingStyle::Stew
    }
}

fn push_descriptor(
    groups: &mut Vec<RecipeTagGroup>,
    tags: &mut Vec<String>,
    label: &str,
    category: DescriptorCategory,
) {
    if tags.iter().any(|existing| existing == label) {
        return;
    }
    tags.push(label.to_string());
    match groups.iter_mut().find(|group| group.category == category) {
        Some(group) => group.tags.push(label.to_string()),
        None => groups.push(RecipeTagGroup {
            category,
            tags: vec![label.to_string()],
        }),
    }
}

/// Validate one player-authored descriptive label.
pub fn validate_descriptive_tag(tag: &str) -> Result<(), RecipeError> {
    let trimmed = tag.trim();
    let invalid = |reason: &str| -> RecipeError {
        RecipeError::InvalidTag {
            tag: tag.to_string(),
            reason: reason.to_string(),
        }
    };
    if trimmed.is_empty() {
        return Err(invalid("不能为空"));
    }
    if trimmed.chars().count() > MAX_TAG_CHARS {
        return Err(invalid("过长"));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(invalid("包含控制字符"));
    }
    if trimmed.chars().any(|c| c.is_numeric()) || trimmed.contains('%') || trimmed.contains('％') {
        return Err(invalid("不能包含数字或百分号"));
    }
    if let Some(fragment) = FORBIDDEN_TAG_FRAGMENTS
        .iter()
        .find(|fragment| trimmed.contains(**fragment))
    {
        return Err(RecipeError::InvalidTag {
            tag: tag.to_string(),
            reason: format!("含有评分/排名含义的词「{fragment}」"),
        });
    }
    Ok(())
}

/// Combine ingredients into a recipe. Output is fully deterministic: the same
/// ingredient list always produces the same recipe.
pub fn generate_recipe(ingredients: &[IngredientKind]) -> Result<Recipe, RecipeError> {
    if ingredients.is_empty() {
        return Err(RecipeError::Empty);
    }
    if ingredients.len() > MAX_RECIPE_INGREDIENTS {
        return Err(RecipeError::TooMany {
            count: ingredients.len(),
        });
    }
    for (i, kind) in ingredients.iter().enumerate() {
        if ingredients[..i].contains(kind) {
            return Err(RecipeError::Duplicate(*kind));
        }
    }

    let style = style_for(ingredients);
    let named: Vec<&IngredientKind> = ingredients.iter().filter(|k| !k.is_seasoning()).collect();
    let name_parts: Vec<&str> = if named.is_empty() {
        ingredients
            .iter()
            .map(|k| k.display_name())
            .take(2)
            .collect()
    } else {
        named.iter().map(|k| k.display_name()).take(3).collect()
    };
    let name = format!("{}{}", name_parts.concat(), style.label());

    let mut tags: Vec<String> = Vec::new();
    let mut tag_groups: Vec<RecipeTagGroup> = Vec::new();
    for kind in ingredients {
        for descriptor in kind.descriptors() {
            push_descriptor(
                &mut tag_groups,
                &mut tags,
                descriptor.label,
                descriptor.category,
            );
        }
    }
    let (style_tag, style_category) = style.descriptor();
    push_descriptor(&mut tag_groups, &mut tags, style_tag, style_category);
    push_descriptor(
        &mut tag_groups,
        &mut tags,
        "宴席",
        DescriptorCategory::Occasion,
    );
    push_descriptor(
        &mut tag_groups,
        &mut tags,
        "热食",
        DescriptorCategory::Occasion,
    );
    tag_groups.sort_by_key(|group| group.category);

    // Canonical id: sorted unique ingredient names.
    let mut canonical: Vec<&'static str> = ingredients.iter().map(|k| k.as_str()).collect();
    canonical.sort_unstable();
    let id = format!("recipe:{}", canonical.join("+"));

    let ingredient_names: Vec<&str> = ingredients.iter().map(|k| k.display_name()).collect();
    let description = format!(
        "以{}入馔，{}成味；风味取向：{}。",
        ingredient_names.join("、"),
        style.label(),
        tags.join("、")
    );

    Ok(Recipe {
        id,
        name,
        style,
        ingredients: ingredients.to_vec(),
        tags,
        tag_groups,
        description,
        steps: CookingStep::ALL.to_vec(),
    })
}

/// A player-authored recipe idea (title + ingredient combination + note +
/// optional descriptive labels).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeBlueprint {
    pub title: String,
    pub ingredients: Vec<IngredientKind>,
    #[serde(default)]
    pub note: String,
    /// Optional player-authored descriptive labels (no numbers or ranking words).
    #[serde(default)]
    pub tags: Vec<String>,
}

impl RecipeBlueprint {
    pub fn validate(&self) -> Result<(), RecipeError> {
        if self.title.trim().is_empty() || self.title.chars().count() > 40 {
            return Err(RecipeError::InvalidTitle { max: 40 });
        }
        if self.note.chars().count() > 200 {
            return Err(RecipeError::NoteTooLong { max: 200 });
        }
        generate_recipe(&self.ingredients)?;
        if self.tags.len() > MAX_BLUEPRINT_TAGS {
            return Err(RecipeError::TooManyTags {
                max: MAX_BLUEPRINT_TAGS,
                count: self.tags.len(),
            });
        }
        for (i, tag) in self.tags.iter().enumerate() {
            validate_descriptive_tag(tag)?;
            let trimmed = tag.trim();
            if self.tags[..i]
                .iter()
                .any(|earlier| earlier.trim() == trimmed)
            {
                return Err(RecipeError::InvalidTag {
                    tag: tag.clone(),
                    reason: "标签重复".into(),
                });
            }
        }
        Ok(())
    }

    /// Build the recipe using the authored title as its name and merging the
    /// authored descriptive labels into the generated ones.
    pub fn to_recipe(&self) -> Result<Recipe, RecipeError> {
        self.validate()?;
        let mut recipe = generate_recipe(&self.ingredients)?;
        recipe.name = self.title.trim().to_string();
        let custom: Vec<&str> = self.tags.iter().map(|tag| tag.trim()).collect();
        for tag in &custom {
            push_descriptor(
                &mut recipe.tag_groups,
                &mut recipe.tags,
                tag,
                DescriptorCategory::Custom,
            );
        }
        if !custom.is_empty() {
            recipe.description = format!("{}自定标签：{}。", recipe.description, custom.join("、"));
        }
        Ok(recipe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_descriptive(recipe: &Recipe) {
        for text in [&recipe.name, &recipe.description] {
            assert!(!text.chars().any(|c| c.is_numeric()), "digits in {text}");
            assert!(!text.contains('分'), "score-like word in {text}");
            assert!(!text.contains('%'), "percent in {text}");
        }
        for tag in &recipe.tags {
            validate_descriptive_tag(tag).unwrap();
        }
        // Tags are unique and each belongs to exactly one category group.
        let mut unique = recipe.tags.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), recipe.tags.len());
        let mut grouped = Vec::new();
        for group in &recipe.tag_groups {
            assert!(!group.tags.is_empty());
            for tag in &group.tags {
                assert!(recipe.tags.contains(tag), "stray grouped tag {tag}");
                grouped.push(tag.clone());
            }
        }
        grouped.sort();
        assert_eq!(grouped, unique);
        // Groups are canonically ordered by category.
        let mut categories: Vec<DescriptorCategory> =
            recipe.tag_groups.iter().map(|g| g.category).collect();
        let sorted = {
            let mut c = categories.clone();
            c.sort();
            c
        };
        assert_eq!(categories, sorted);
        categories.dedup();
        assert_eq!(categories.len(), recipe.tag_groups.len());
    }

    #[test]
    fn recipe_is_deterministic_and_descriptive() {
        let ingredients = [
            IngredientKind::Cabbage,
            IngredientKind::Tofu,
            IngredientKind::Scallion,
        ];
        let a = generate_recipe(&ingredients).unwrap();
        let b = generate_recipe(&ingredients).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.id, "recipe:cabbage+scallion+tofu");
        assert_eq!(a.name, "白菜豆腐小葱清炖");
        assert_eq!(a.style, CookingStyle::Stew);
        assert_eq!(a.ingredients, ingredients);
        assert!(a.tags.contains(&"清甜".to_string()));
        assert!(a.tags.contains(&"柔嫩".to_string()));
        assert!(a.tags.contains(&"热食".to_string()));
        assert_eq!(a.steps.len(), CookingStep::ALL.len());
        assert_descriptive(&a);
        // Categorised views expose the same labels.
        assert!(a.tags_in(DescriptorCategory::Flavor).contains(&"清甜"));
        assert!(a.tags_in(DescriptorCategory::Texture).contains(&"柔嫩"));
        assert!(a.tags_in(DescriptorCategory::Occasion).contains(&"宴席"));
    }

    #[test]
    fn style_rules_are_stable() {
        let soy = generate_recipe(&[IngredientKind::Pork, IngredientKind::SoySauce]).unwrap();
        assert!(soy.name.ends_with("红烧"));
        assert_eq!(soy.style, CookingStyle::Braise);
        assert!(soy.tags.contains(&"浓香".to_string()));

        let fish = generate_recipe(&[IngredientKind::Fish, IngredientKind::Ginger]).unwrap();
        assert!(fish.name.ends_with("清蒸"));
        assert_eq!(fish.style, CookingStyle::Steam);
        assert!(fish.tags.contains(&"鲜嫩".to_string()));

        let rice = generate_recipe(&[IngredientKind::Rice, IngredientKind::Egg]).unwrap();
        assert!(rice.name.ends_with("烩饭"));
        assert_eq!(rice.style, CookingStyle::Rice);
        assert!(rice.tags.contains(&"温润".to_string()));

        let chili = generate_recipe(&[IngredientKind::Chili, IngredientKind::Chicken]).unwrap();
        assert!(chili.name.ends_with("小炒"));
        assert_eq!(chili.style, CookingStyle::StirFry);
        assert!(chili.tags.contains(&"镬气".to_string()));

        let seasoning_only =
            generate_recipe(&[IngredientKind::SoySauce, IngredientKind::StarAnise]).unwrap();
        assert!(seasoning_only.name.ends_with("红烧"));
        assert_eq!(seasoning_only.style, CookingStyle::Braise);
        assert_descriptive(&seasoning_only);

        for style in CookingStyle::ALL {
            assert!(!style.label().is_empty());
            assert!(!style.as_str().is_empty());
            let (tag, _) = style.descriptor();
            validate_descriptive_tag(tag).unwrap();
        }
    }

    #[test]
    fn all_single_and_pair_combinations_are_descriptive() {
        for kind in IngredientKind::ALL {
            let recipe = generate_recipe(&[kind]).unwrap();
            assert_descriptive(&recipe);
        }
        for (i, a) in IngredientKind::ALL.iter().enumerate() {
            for b in &IngredientKind::ALL[i + 1..] {
                let recipe = generate_recipe(&[*a, *b]).unwrap();
                assert_descriptive(&recipe);
                assert!(recipe.name.ends_with(recipe.style.label()));
                assert!(recipe.steps.len() == CookingStep::ALL.len());
            }
        }
    }

    #[test]
    fn ingredient_list_is_canonical_in_id_regardless_of_order() {
        let a = generate_recipe(&[IngredientKind::Tofu, IngredientKind::Cabbage]).unwrap();
        let b = generate_recipe(&[IngredientKind::Cabbage, IngredientKind::Tofu]).unwrap();
        assert_eq!(a.id, b.id);
    }

    #[test]
    fn invalid_combinations_are_rejected() {
        assert_eq!(generate_recipe(&[]).unwrap_err(), RecipeError::Empty);
        assert_eq!(
            generate_recipe(&[IngredientKind::Tofu, IngredientKind::Tofu]).unwrap_err(),
            RecipeError::Duplicate(IngredientKind::Tofu)
        );
        let too_many = [
            IngredientKind::Tofu,
            IngredientKind::Cabbage,
            IngredientKind::Pork,
            IngredientKind::Chili,
            IngredientKind::Garlic,
        ];
        assert_eq!(
            generate_recipe(&too_many).unwrap_err(),
            RecipeError::TooMany { count: 5 }
        );
    }

    #[test]
    fn blueprint_validation_and_title_override() {
        let blueprint = RecipeBlueprint {
            title: "外婆的暖锅".into(),
            ingredients: vec![IngredientKind::Cabbage, IngredientKind::Tofu],
            note: "冬天吃很暖".into(),
            tags: vec!["冬日暖身".into(), "家常味".into()],
        };
        blueprint.validate().unwrap();
        let recipe = blueprint.to_recipe().unwrap();
        assert_eq!(recipe.name, "外婆的暖锅");
        assert!(recipe.tags.contains(&"冬日暖身".to_string()));
        assert!(recipe.tags.contains(&"家常味".to_string()));
        assert_eq!(
            recipe.tags_in(DescriptorCategory::Custom),
            vec!["冬日暖身", "家常味"]
        );
        assert!(recipe.description.contains("自定标签：冬日暖身、家常味。"));
        assert_descriptive(&recipe);

        let empty = RecipeBlueprint {
            title: "  ".into(),
            ingredients: vec![IngredientKind::Tofu],
            note: String::new(),
            tags: Vec::new(),
        };
        assert!(matches!(
            empty.validate(),
            Err(RecipeError::InvalidTitle { .. })
        ));
        let too_long = RecipeBlueprint {
            title: "菜".repeat(41),
            ingredients: vec![IngredientKind::Tofu],
            note: String::new(),
            tags: Vec::new(),
        };
        assert!(too_long.validate().is_err());
    }

    #[test]
    fn blueprint_tags_reject_numeric_or_ranking_wording() {
        let base = |tags: Vec<String>| RecipeBlueprint {
            title: "暖锅".into(),
            ingredients: vec![IngredientKind::Tofu],
            note: String::new(),
            tags,
        };
        for bad in ["满分", "五星", "第一", "最佳", "T0", "S级", "加成", "排名"] {
            let err = base(vec![bad.into()]).validate().unwrap_err();
            assert!(
                matches!(err, RecipeError::InvalidTag { .. }),
                "tag `{bad}` should be rejected, got {err:?}"
            );
        }
        assert!(base(vec!["  ".into()]).validate().is_err());
        assert!(base(vec!["字".repeat(MAX_TAG_CHARS + 1)])
            .validate()
            .is_err());
        assert!(base(vec!["暖身".into(), "暖身".into()]).validate().is_err());
        let too_many: Vec<String> = (0..MAX_BLUEPRINT_TAGS + 1)
            .map(|i| format!("标签{}", "甲乙丙丁戊己庚".chars().nth(i).unwrap()))
            .collect();
        assert!(matches!(
            base(too_many).validate(),
            Err(RecipeError::TooManyTags { .. })
        ));
        // Descriptive tags pass.
        base(vec!["清鲜".into(), "冬日暖身".into(), "家常".into()])
            .validate()
            .unwrap();
    }
}
