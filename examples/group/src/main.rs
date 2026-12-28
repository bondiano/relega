//! Runnable offline demonstration of the Relega group bot (`relega-group`).

use relega_group::{GLOBAL_MESSAGES_KEY, REMINDER_HANDLER_NAME, parse_reminder_args};

fn main() {
    let parsed = parse_reminder_args("5 water the plants");
    println!(
        "Relega Group Bot ready (global key={GLOBAL_MESSAGES_KEY}, handler={REMINDER_HANDLER_NAME}, sample={parsed:?})"
    );
}
