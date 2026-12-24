//! [`Recipe`]: recipes a plugin adds at runtime, and the players' recipe books.

use soulshale_abi::recipes::{self as raw_recipes, choice_kind, recipe_category, recipe_type};
use soulshale_abi::{self as abi, item_stack};

use crate::error::Result;
use crate::item::ItemStack;
use crate::player::PlayerMut;
use crate::raw;

/// What a slot of a recipe accepts: one of several items, the items of a tag, or exact stacks.
/// Made from a string as recipe files write it: `"minecraft:stick"`, or `"#minecraft:planks"`
/// for a tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ingredient {
    choices: Vec<(u32, String)>,
}

impl Ingredient {
    /// One of several items (`["minecraft:coal", "minecraft:charcoal"]`).
    pub fn any_of<S: Into<String>>(items: impl IntoIterator<Item = S>) -> Ingredient {
        Ingredient {
            choices: items
                .into_iter()
                .map(|item| (choice_kind::ITEM, item.into()))
                .collect(),
        }
    }

    /// Exact stacks (Bukkit's `ExactChoice`): a stack matches one of the same item with the
    /// same components, its count aside.
    pub fn exact<'s>(stacks: impl IntoIterator<Item = &'s ItemStack>) -> Result<Ingredient> {
        let choices = stacks
            .into_iter()
            .map(|stack| Ok((choice_kind::STACK, stack.to_snbt()?)))
            .collect::<Result<_>>()?;
        Ok(Ingredient { choices })
    }

    fn raw(&self) -> Vec<raw_recipes::RecipeChoice> {
        self.choices
            .iter()
            .map(|(kind, key)| raw_recipes::RecipeChoice {
                kind: *kind,
                key: abi::Str::new(key),
            })
            .collect()
    }
}

impl From<&str> for Ingredient {
    fn from(name: &str) -> Ingredient {
        let choice = match name.strip_prefix('#') {
            Some(tag) => (choice_kind::TAG, tag.to_owned()),
            None => (choice_kind::ITEM, name.to_owned()),
        };
        Ingredient {
            choices: vec![choice],
        }
    }
}

/// A recipe to add with [`Recipe::add`]. Its key is `namespace:path`; without a namespace it
/// gets the plugin's id.
///
/// ```no_run
/// # use soulshale_plugin::{Recipe, prelude::*};
/// # fn f() -> Result<()> {
/// Recipe::shaped("saddle", ItemStack::of("minecraft:saddle", 1)?)
///     .pattern(["LLL", "I I"])
///     .symbol('L', "minecraft:leather")
///     .symbol('I', "minecraft:iron_ingot")
///     .add()?;
/// Recipe::smelting("flesh", "minecraft:rotten_flesh", ItemStack::of("minecraft:leather", 1)?)
///     .experience(0.1)
///     .add()?;
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct Recipe {
    key: String,
    kind: u32,
    category: u32,
    group: String,
    result: ItemStack,
    pattern: Vec<String>,
    symbols: Vec<(char, Ingredient)>,
    ingredients: Vec<Ingredient>,
    experience: f32,
    cooking_time: i32,
    show_notification: bool,
    trim_pattern: String,
}

impl Recipe {
    fn new(kind: u32, key: &str, ingredients: Vec<Ingredient>, result: ItemStack) -> Recipe {
        Recipe {
            key: key.to_owned(),
            kind,
            category: recipe_category::UNKNOWN,
            group: String::new(),
            result,
            pattern: Vec::new(),
            symbols: Vec::new(),
            ingredients,
            experience: 0.0,
            cooking_time: 0,
            show_notification: true,
            trim_pattern: String::new(),
        }
    }

    /// A shaped crafting recipe: its rows are [`Recipe::pattern`], their symbols
    /// [`Recipe::symbol`].
    #[must_use]
    pub fn shaped(key: &str, result: ItemStack) -> Recipe {
        Recipe::new(recipe_type::SHAPED, key, Vec::new(), result)
    }

    /// A shapeless crafting recipe of the [`Recipe::ingredient`]s added to it.
    #[must_use]
    pub fn shapeless(key: &str, result: ItemStack) -> Recipe {
        Recipe::new(recipe_type::SHAPELESS, key, Vec::new(), result)
    }

    /// A crafting recipe that turns `input` into the result with `material` and keeps the
    /// input's components, as dyeing a shulker box does.
    #[must_use]
    pub fn transmute(
        key: &str,
        input: impl Into<Ingredient>,
        material: impl Into<Ingredient>,
        result: ItemStack,
    ) -> Recipe {
        let ingredients = vec![input.into(), material.into()];
        Recipe::new(recipe_type::TRANSMUTE, key, ingredients, result)
    }

    /// A furnace recipe (200 ticks).
    #[must_use]
    pub fn smelting(key: &str, input: impl Into<Ingredient>, result: ItemStack) -> Recipe {
        Recipe::new(recipe_type::SMELTING, key, vec![input.into()], result).cooking_time(200)
    }

    /// A blast furnace recipe (100 ticks).
    #[must_use]
    pub fn blasting(key: &str, input: impl Into<Ingredient>, result: ItemStack) -> Recipe {
        Recipe::new(recipe_type::BLASTING, key, vec![input.into()], result).cooking_time(100)
    }

    /// A smoker recipe (100 ticks).
    #[must_use]
    pub fn smoking(key: &str, input: impl Into<Ingredient>, result: ItemStack) -> Recipe {
        Recipe::new(recipe_type::SMOKING, key, vec![input.into()], result).cooking_time(100)
    }

    /// A campfire recipe (600 ticks).
    #[must_use]
    pub fn campfire(key: &str, input: impl Into<Ingredient>, result: ItemStack) -> Recipe {
        let ingredients = vec![input.into()];
        Recipe::new(recipe_type::CAMPFIRE_COOKING, key, ingredients, result).cooking_time(600)
    }

    /// A stonecutter recipe.
    #[must_use]
    pub fn stonecutting(key: &str, input: impl Into<Ingredient>, result: ItemStack) -> Recipe {
        Recipe::new(recipe_type::STONECUTTING, key, vec![input.into()], result)
    }

    /// A smithing table recipe that turns `base` into the result.
    #[must_use]
    pub fn smithing(
        key: &str,
        template: impl Into<Ingredient>,
        base: impl Into<Ingredient>,
        addition: impl Into<Ingredient>,
        result: ItemStack,
    ) -> Recipe {
        let ingredients = vec![template.into(), base.into(), addition.into()];
        Recipe::new(recipe_type::SMITHING_TRANSFORM, key, ingredients, result)
    }

    /// A smithing table recipe that puts the trim pattern `pattern` (`minecraft:coast`) on
    /// `base`.
    #[must_use]
    pub fn smithing_trim(
        key: &str,
        template: impl Into<Ingredient>,
        base: impl Into<Ingredient>,
        addition: impl Into<Ingredient>,
        pattern: &str,
    ) -> Recipe {
        let ingredients = vec![template.into(), base.into(), addition.into()];
        let none = ItemStack::from_handle(item_stack::EMPTY);
        let mut recipe = Recipe::new(recipe_type::SMITHING_TRIM, key, ingredients, none);
        pattern.clone_into(&mut recipe.trim_pattern);
        recipe
    }

    /// A brewing stand recipe.
    #[must_use]
    pub fn brewing(
        key: &str,
        input: impl Into<Ingredient>,
        reagent: impl Into<Ingredient>,
        result: ItemStack,
    ) -> Recipe {
        let ingredients = vec![input.into(), reagent.into()];
        Recipe::new(recipe_type::BREWING, key, ingredients, result)
    }

    /// The rows of a shaped recipe: at most 3 of at most 3 symbols, a space for an empty slot.
    #[must_use]
    pub fn pattern<S: Into<String>>(mut self, rows: impl IntoIterator<Item = S>) -> Recipe {
        self.pattern = rows.into_iter().map(Into::into).collect();
        self
    }

    /// What a symbol of the pattern stands for.
    #[must_use]
    pub fn symbol(mut self, symbol: char, ingredient: impl Into<Ingredient>) -> Recipe {
        self.symbols.push((symbol, ingredient.into()));
        self
    }

    /// Adds an ingredient to a shapeless recipe.
    #[must_use]
    pub fn ingredient(mut self, ingredient: impl Into<Ingredient>) -> Recipe {
        self.ingredients.push(ingredient.into());
        self
    }

    /// The experience a cooking recipe gives.
    #[must_use]
    pub fn experience(mut self, experience: f32) -> Recipe {
        self.experience = experience;
        self
    }

    /// The ticks a cooking recipe takes.
    #[must_use]
    pub fn cooking_time(mut self, ticks: i32) -> Recipe {
        self.cooking_time = ticks;
        self
    }

    /// Its tab in the recipe book ([`abi::recipes::recipe_category`]).
    #[must_use]
    pub fn category(mut self, category: u32) -> Recipe {
        self.category = category;
        self
    }

    /// The recipe book shows the recipes of a group as one.
    #[must_use]
    pub fn group(mut self, group: &str) -> Recipe {
        group.clone_into(&mut self.group);
        self
    }

    /// Whether a player who discovers it gets a toast (by default).
    #[must_use]
    pub fn notification(mut self, show: bool) -> Recipe {
        self.show_notification = show;
        self
    }

    /// Adds it, from [`Plugin::enable`](crate::Plugin::enable) on and from any thread; `false`
    /// when a recipe of its key exists. Players get it with the next tick, and it goes when the
    /// plugin is disabled. Fails with
    /// [`ErrorCode::InvalidArgument`](crate::ErrorCode::InvalidArgument) for a recipe the
    /// server's recipe manager rejects.
    pub fn add(&self) -> Result<bool> {
        // SAFETY: the lists of the record live until the closure returns.
        self.with_raw(|recipe| unsafe { raw::recipes::add(recipe) })
    }

    /// Lends the record, whose lists live until `f` returns.
    fn with_raw<R>(&self, f: impl FnOnce(&raw_recipes::Recipe) -> R) -> R {
        let pattern: Vec<abi::Str> = self.pattern.iter().map(|row| abi::Str::new(row)).collect();
        let symbol_choices: Vec<_> = self.symbols.iter().map(|(_, i)| i.raw()).collect();
        let symbols: Vec<_> = self
            .symbols
            .iter()
            .zip(&symbol_choices)
            .map(|((symbol, _), choices)| raw_recipes::PatternKey {
                symbol: u32::from(*symbol),
                ingredient: raw_recipes::RecipeIngredient {
                    choices: abi::Items::new(choices),
                },
            })
            .collect();
        let choices: Vec<_> = self.ingredients.iter().map(Ingredient::raw).collect();
        let ingredients: Vec<_> = choices
            .iter()
            .map(|choices| raw_recipes::RecipeIngredient {
                choices: abi::Items::new(choices),
            })
            .collect();
        f(&raw_recipes::Recipe {
            size: abi::size_of::<raw_recipes::Recipe>(),
            key: abi::Str::new(&self.key),
            recipe_type: self.kind,
            category: self.category,
            group: abi::Str::new(&self.group),
            result: self.result.handle(),
            pattern: abi::Items::new(&pattern),
            keys: abi::Items::new(&symbols),
            ingredients: abi::Items::new(&ingredients),
            experience: self.experience,
            cooking_time: self.cooking_time,
            show_notification: abi::Bool::from(self.show_notification),
            trim_pattern: abi::Str::new(&self.trim_pattern),
        })
    }

    /// The keys of every loaded recipe.
    pub fn all() -> Result<Vec<String>> {
        raw::strings(raw::recipes::list)
    }

    /// Removes a recipe of a plugin or, until the server stops, of a data pack; `false` when
    /// there is none. A key without a namespace names the plugin's recipe first, then the
    /// `minecraft` one.
    pub fn remove(key: &str) -> Result<bool> {
        raw::recipes::remove(key)
    }
}

impl PlayerMut<'_> {
    /// The keys of the recipes it has discovered.
    pub fn discovered_recipes(&self) -> Result<Vec<String>> {
        raw::strings(|out| raw::recipes::discovered(self.ctx(), self.uuid(), out))
    }

    /// Lets it discover or forget a recipe, as `/recipe give` and `/recipe take`; `false` when
    /// that changed nothing.
    pub fn discover_recipe(&self, key: &str, discovered: bool) -> Result<bool> {
        raw::recipes::discover(self.ctx(), self.uuid(), key, discovered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nested lists of the record point to what the recipe holds: every row, symbol and
    /// choice reads back while the record is lent.
    #[test]
    fn the_record_lends_the_recipes_lists() {
        let none = || ItemStack::from_handle(item_stack::EMPTY);
        // SAFETY: only called on the strings of a record during `with_raw`.
        let text = |s: abi::Str| unsafe { crate::text::str(s) }.to_owned();
        let choices = |i: &raw_recipes::RecipeIngredient| -> Vec<(u32, String)> {
            // SAFETY: as above, for its lists.
            let choices = unsafe { i.choices.as_slice() };
            choices.iter().map(|c| (c.kind, text(c.key))).collect()
        };
        let item = |name: &str| (choice_kind::ITEM, name.to_owned());

        let torch = Recipe::shaped("torch", none())
            .pattern(["C", "S"])
            .symbol('C', Ingredient::any_of(["coal", "charcoal"]))
            .symbol('S', "#minecraft:planks");
        torch.with_raw(|r| {
            // SAFETY: as above.
            let (rows, symbols) = unsafe { (r.pattern.as_slice(), r.keys.as_slice()) };
            assert_eq!(
                rows.iter().map(|r| text(*r)).collect::<Vec<_>>(),
                ["C", "S"]
            );
            assert_eq!(symbols[0].symbol, u32::from('C'));
            assert_eq!(
                choices(&symbols[0].ingredient),
                [item("coal"), item("charcoal")]
            );
            assert_eq!(
                choices(&symbols[1].ingredient),
                [(choice_kind::TAG, "minecraft:planks".to_owned())]
            );
        });

        let trim = Recipe::smithing_trim("trim", "a", "b", "c", "minecraft:coast");
        trim.with_raw(|r| {
            // SAFETY: as above.
            let ingredients = unsafe { r.ingredients.as_slice() };
            let read: Vec<_> = ingredients.iter().flat_map(choices).collect();
            assert_eq!(read, [item("a"), item("b"), item("c")]);
            assert_eq!(text(r.trim_pattern), "minecraft:coast");
        });
    }
}
