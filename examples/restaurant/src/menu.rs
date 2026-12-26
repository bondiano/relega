//! Restaurant menu catalog scaffold (ready for `D4`/`D5` dialog screens and widgets).

use std::collections::BTreeMap;

use crate::i18n::{Locale, TextKey, t};

/// Menu category identifier.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CategoryId(pub String);

/// Localized menu category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    /// Stable identifier.
    pub id: CategoryId,
    /// English title.
    pub title_en: String,
    /// Russian title.
    pub title_ru: String,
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
}

/// Mutable in-memory restaurant menu catalog supporting category/dish lookup and live deletion.
#[derive(Clone, Debug, Default)]
pub struct MenuCatalog {
    categories: BTreeMap<CategoryId, Category>,
    dishes: BTreeMap<String, Dish>,
}

impl MenuCatalog {
    /// Seed a default bistro menu with starters and mains.
    #[must_use]
    pub fn sample() -> Self {
        let mut catalog = Self::default();
        let starters = CategoryId("starters".into());
        let mains = CategoryId("mains".into());

        catalog.categories.insert(
            starters.clone(),
            Category {
                id: starters.clone(),
                title_en: "Starters".into(),
                title_ru: "Закуски".into(),
            },
        );
        catalog.categories.insert(
            mains.clone(),
            Category {
                id: mains.clone(),
                title_en: "Mains".into(),
                title_ru: "Основные блюда".into(),
            },
        );

        catalog.dishes.insert(
            "bruschetta".into(),
            Dish {
                id: "bruschetta".into(),
                category: starters,
                name_en: "Tomato Bruschetta".into(),
                name_ru: "Брускетта с томатами".into(),
                price_cents: 950,
            },
        );
        catalog.dishes.insert(
            "salmon".into(),
            Dish {
                id: "salmon".into(),
                category: mains,
                name_en: "Grilled Salmon".into(),
                name_ru: "Лосось на гриле".into(),
                price_cents: 2_400,
            },
        );
        catalog
    }

    /// List all menu categories in deterministic order.
    pub fn categories(&self) -> Vec<&Category> {
        self.categories.values().collect()
    }

    /// List dishes belonging to `category`.
    pub fn dishes_in(&self, category: &CategoryId) -> Vec<&Dish> {
        self.dishes
            .values()
            .filter(|dish| &dish.category == category)
            .collect()
    }

    /// Remove a dish from the catalog (simulating a DB edit between screen renders).
    pub fn remove_dish(&mut self, dish_id: &str) -> bool {
        self.dishes.remove(dish_id).is_some()
    }

    /// Render a single dish view, or a localized explanation if it was deleted.
    #[must_use]
    pub fn render_dish(&self, dish_id: &str, locale: Locale) -> String {
        match self.dishes.get(dish_id) {
            Some(dish) => format!(
                "{} — ${}.{:02}",
                dish.name(locale),
                dish.price_cents / 100,
                dish.price_cents % 100
            ),
            None => t(locale, TextKey::DishNotFound).to_owned(),
        }
    }
}
