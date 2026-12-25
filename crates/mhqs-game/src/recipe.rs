// SPDX-License-Identifier: Apache-2.0
//! Deterministic recipe combination from ingredients with descriptive tags.
//!
//! Recipes describe flavor and texture in words only: there are no scores,
//! ratings, rarity tiers, completion percentages or numeric bonuses anywhere.

use serde::{Deserialize, Serialize};

use crate::ingredient::IngredientKind;

pub const MAX_RECIPE_INGREDIENTS: usize = 4;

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

/// A generated recipe: combination name, ingredients and descriptive tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    /// Stable identifier derived from the canonical ingredient set.
    pub id: String,
    /// Descriptive dish name, e.g. `白菜豆腐清炖`.
    pub name: String,
    /// Ingredients in the order provided by the chef.
    pub ingredients: Vec<IngredientKind>,
    /// Unique descriptive flavor/texture labels.
    pub tags: Vec<String>,
    /// One-line description with no numeric values.
    pub description: String,
    pub steps: Vec<CookingStep>,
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
}

fn style_for(ingredients: &[IngredientKind]) -> (&'static str, &'static str) {
    let has = |k: IngredientKind| ingredients.contains(&k);
    if has(IngredientKind::SoySauce) {
        ("红烧", "浓香")
    } else if has(IngredientKind::Fish) || has(IngredientKind::Shrimp) {
        ("清蒸", "鲜嫩")
    } else if has(IngredientKind::Rice) {
        ("烩饭", "温润")
    } else if has(IngredientKind::Chili) {
        ("小炒", "镬气")
    } else {
        ("清炖", "清爽")
    }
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

    let (style, style_tag) = style_for(ingredients);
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
    let name = format!("{}{}", name_parts.concat(), style);

    let mut tags: Vec<String> = Vec::new();
    let mut push_tag = |tag: &str| {
        if !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
    };
    for kind in ingredients {
        for tag in kind.tags() {
            push_tag(tag);
        }
    }
    push_tag(style_tag);
    push_tag("宴席");
    push_tag("热食");

    // Canonical id: sorted unique ingredient names.
    let mut canonical: Vec<&'static str> = ingredients.iter().map(|k| k.as_str()).collect();
    canonical.sort_unstable();
    let id = format!("recipe:{}", canonical.join("+"));

    let ingredient_names: Vec<&str> = ingredients.iter().map(|k| k.display_name()).collect();
    let description = format!(
        "以{}入馔，{}成味；风味取向：{}。",
        ingredient_names.join("、"),
        style,
        tags.join("、")
    );

    Ok(Recipe {
        id,
        name,
        ingredients: ingredients.to_vec(),
        tags,
        description,
        steps: CookingStep::ALL.to_vec(),
    })
}

/// A player-authored recipe idea (title + ingredient combination + note).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeBlueprint {
    pub title: String,
    pub ingredients: Vec<IngredientKind>,
    #[serde(default)]
    pub note: String,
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
        Ok(())
    }

    /// Build the recipe using the authored title as its name.
    pub fn to_recipe(&self) -> Result<Recipe, RecipeError> {
        self.validate()?;
        let mut recipe = generate_recipe(&self.ingredients)?;
        recipe.name = self.title.trim().to_string();
        Ok(recipe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(a.ingredients, ingredients);
        assert!(a.tags.contains(&"清甜".to_string()));
        assert!(a.tags.contains(&"柔嫩".to_string()));
        assert!(a.tags.contains(&"热食".to_string()));
        assert_eq!(a.steps.len(), CookingStep::ALL.len());
        // Deduplication: tags must be unique.
        let mut unique = a.tags.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), a.tags.len());
        // No numeric scoring anywhere in generated text.
        for text in [&a.name, &a.description] {
            assert!(!text.chars().any(|c| c.is_ascii_digit()));
            assert!(!text.contains('分'));
            assert!(!text.contains('%'));
        }
        for tag in &a.tags {
            assert!(!tag.chars().any(|c| c.is_ascii_digit()));
        }
    }

    #[test]
    fn style_rules_are_stable() {
        let soy = generate_recipe(&[IngredientKind::Pork, IngredientKind::SoySauce]).unwrap();
        assert!(soy.name.ends_with("红烧"));
        let fish = generate_recipe(&[IngredientKind::Fish, IngredientKind::Ginger]).unwrap();
        assert!(fish.name.ends_with("清蒸"));
        let rice = generate_recipe(&[IngredientKind::Rice, IngredientKind::Egg]).unwrap();
        assert!(rice.name.ends_with("烩饭"));
        let chili = generate_recipe(&[IngredientKind::Chili, IngredientKind::Chicken]).unwrap();
        assert!(chili.name.ends_with("小炒"));
        let seasoning_only =
            generate_recipe(&[IngredientKind::SoySauce, IngredientKind::StarAnise]).unwrap();
        assert!(seasoning_only.name.ends_with("红烧"));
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
        };
        blueprint.validate().unwrap();
        let recipe = blueprint.to_recipe().unwrap();
        assert_eq!(recipe.name, "外婆的暖锅");
        let empty = RecipeBlueprint {
            title: "  ".into(),
            ingredients: vec![IngredientKind::Tofu],
            note: String::new(),
        };
        assert!(matches!(
            empty.validate(),
            Err(RecipeError::InvalidTitle { .. })
        ));
        let too_long = RecipeBlueprint {
            title: "菜".repeat(41),
            ingredients: vec![IngredientKind::Tofu],
            note: String::new(),
        };
        assert!(too_long.validate().is_err());
    }
}
