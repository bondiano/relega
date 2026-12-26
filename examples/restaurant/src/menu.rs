//! Mutable restaurant menu catalog backing the `D4`/`D5` Menu Dialog.

use std::collections::BTreeMap;

use relega_i18n::Catalog;

use crate::i18n::Locale;

/// Menu category identifier.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CategoryId(pub String);

/// Localized menu category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    /// Stable identifier.
    pub id: CategoryId,
    /// Display icon emoji.
    pub emoji: String,
    /// English title.
    pub title_en: String,
    /// Russian title.
    pub title_ru: String,
    /// Advertised item count displayed on category overview buttons.
    pub advertised_count: usize,
}

impl Category {
    /// Return localized category title.
    #[must_use]
    pub fn title(&self, locale: Locale) -> &str {
        match locale {
            Locale::En => &self.title_en,
            Locale::Ru => &self.title_ru,
        }
    }
}

/// Localized dish record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dish {
    /// Stable dish identifier.
    pub id: String,
    /// Owning category.
    pub category: CategoryId,
    /// English name.
    pub name_en: String,
    /// Russian name.
    pub name_ru: String,
    /// Price in minor currency units (cents).
    pub price_cents: u32,
}

impl Dish {
    /// Return localized dish title.
    #[must_use]
    pub fn name(&self, locale: Locale) -> &str {
        match locale {
            Locale::En => &self.name_en,
            Locale::Ru => &self.name_ru,
        }
    }

    /// Format price as `$D.CC`.
    #[must_use]
    pub fn price_display(&self) -> String {
        format!("${}.{:02}", self.price_cents / 100, self.price_cents % 100)
    }
}

/// Mutable in-memory restaurant menu catalog supporting category/dish lookup and live deletion.
#[derive(Clone, Debug, Default)]
pub struct MenuCatalog {
    category_order: Vec<CategoryId>,
    categories: BTreeMap<CategoryId, Category>,
    dishes: BTreeMap<String, Dish>,
}

impl MenuCatalog {
    /// Seed the Bella Vista menu matching Telega's 6 categories plus live dishes.
    #[must_use]
    pub fn sample() -> Self {
        let mut catalog = Self::default();
        let specs = [
            ("Appetizers", "🥗", "Appetizers", "Закуски", 8),
            ("Main Courses", "🍖", "Main Courses", "Основные блюда", 12),
            ("Pasta", "🍝", "Pasta", "Паста", 10),
            ("Pizza", "🍕", "Pizza", "Пицца", 15),
            ("Desserts", "🍰", "Desserts", "Десерты", 6),
            ("Beverages", "🥤", "Beverages", "Напитки", 20),
        ];
        for (id, emoji, en, ru, count) in specs {
            let cid = CategoryId(id.to_owned());
            catalog.category_order.push(cid.clone());
            catalog.categories.insert(
                cid.clone(),
                Category {
                    id: cid,
                    emoji: emoji.to_owned(),
                    title_en: en.to_owned(),
                    title_ru: ru.to_owned(),
                    advertised_count: count,
                },
            );
        }

        catalog.add_dish(
            "bruschetta",
            "Appetizers",
            "Tomato Bruschetta",
            "Брускетта с томатами",
            950,
        );
        catalog.add_dish(
            "carpaccio",
            "Appetizers",
            "Beef Carpaccio",
            "Карпаччо из говядины",
            1_450,
        );
        catalog.add_dish(
            "salmon",
            "Main Courses",
            "Grilled Salmon",
            "Лосось на гриле",
            2_400,
        );
        catalog.add_dish(
            "ribeye",
            "Main Courses",
            "Ribeye Steak",
            "Стейк Рибай",
            3_200,
        );
        catalog.add_dish(
            "carbonara",
            "Pasta",
            "Spaghetti Carbonara",
            "Спагетти Карбонара",
            1_700,
        );
        catalog.add_dish(
            "margherita",
            "Pizza",
            "Pizza Margherita",
            "Пицца Маргарита",
            1_500,
        );
        catalog.add_dish(
            "tiramisu",
            "Desserts",
            "Classic Tiramisu",
            "Классический Тирамису",
            900,
        );
        catalog.add_dish(
            "espresso",
            "Beverages",
            "Double Espresso",
            "Двойной эспрессо",
            450,
        );
        catalog
    }

    fn add_dish(
        &mut self,
        id: &str,
        category: &str,
        name_en: &str,
        name_ru: &str,
        price_cents: u32,
    ) {
        self.dishes.insert(
            id.to_owned(),
            Dish {
                id: id.to_owned(),
                category: CategoryId(category.to_owned()),
                name_en: name_en.to_owned(),
                name_ru: name_ru.to_owned(),
                price_cents,
            },
        );
    }

    /// List all menu categories in display order.
    #[must_use]
    pub fn categories(&self) -> Vec<Category> {
        self.category_order
            .iter()
            .filter_map(|id| self.categories.get(id).cloned())
            .collect()
    }

    /// Look up one category by ID.
    #[must_use]
    pub fn category(&self, id: &str) -> Option<Category> {
        self.categories.get(&CategoryId(id.to_owned())).cloned()
    }

    /// List dishes belonging to `category` in deterministic ID order.
    #[must_use]
    pub fn dishes_in(&self, category: &CategoryId) -> Vec<Dish> {
        self.dishes
            .values()
            .filter(|dish| &dish.category == category)
            .cloned()
            .collect()
    }

    /// Look up a single dish by ID.
    #[must_use]
    pub fn dish(&self, dish_id: &str) -> Option<Dish> {
        self.dishes.get(dish_id).cloned()
    }

    /// Remove a dish from the catalog (simulating a DB edit between screen renders).
    pub fn remove_dish(&mut self, dish_id: &str) -> bool {
        self.dishes.remove(dish_id).is_some()
    }

    /// Render a single dish summary, or a localized missing-dish explanation (`parity.md#restaurant` step 2).
    #[must_use]
    pub fn render_dish(&self, dish_id: &str, locale: Locale, i18n: &Catalog) -> String {
        match self.dishes.get(dish_id) {
            Some(dish) => format!("{} — {}", dish.name(locale), dish.price_display()),
            None => i18n.translate(locale.code(), "menu.dish_not_found", &[]),
        }
    }
}
