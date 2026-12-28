//! Integration test for the standalone opt-in adapters consumer (`T4`).

use relega_standalone_adapters_bot::verify_selected_adapters;

#[tokio::test]
async fn selected_adapters_compose_cleanly_outside_workspace() {
    let _router = verify_selected_adapters()
        .await
        .expect("selected adapters must compose cleanly");
}
