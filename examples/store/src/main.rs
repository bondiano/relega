//! Runnable offline demonstration of the Relega Store bot (`relega-store`).

use relega_core::deep_link::DeepLinkKind;
use relega_store::StoreState;

fn main() {
    let state = StoreState::demo(3);
    let link = StoreState::product_deep_link("relega_store_bot", DeepLinkKind::Start, "sku_01")
        .expect("valid product deep link");
    println!(
        "Relega Store catalog ready: {} items, sample deep link: {}",
        state.catalog.len(),
        link.as_str()
    );
}
