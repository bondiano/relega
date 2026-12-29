//! Native deterministic tests proving every `/course/observer/` incident case
//! (01..10) and Chaos Lab is 100% solvable through real `relega-observer` input
//! handling, MVU state transitions, `ratatui` rendering, `relega-cluster::sim::Network`,
//! and `relega-storage::MemoryDurableHost`.

#![forbid(unsafe_code)]

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use relega_observer::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use relega_observer::input;
use relega_observer::model::Model;
use relega_observer::update::update;
use relega_observer::view;
use relega_observer_wasm::evaluator::{WorkstationState, evaluate};
use relega_observer_wasm::world::SimWorld;

struct Harness {
    world: SimWorld,
    model: Model,
    terminal: Terminal<TestBackend>,
}

impl Harness {
    fn new(case_id: &str) -> Self {
        let (mut world, mut model) = SimWorld::for_case(case_id);
        world.initial_sync(&mut model);
        let terminal = Terminal::new(TestBackend::new(120, 38)).expect("test terminal");
        let mut h = Self {
            world,
            model,
            terminal,
        };
        h.render();
        h
    }

    fn key(&mut self, code: KeyCode) {
        self.key_mod(code, KeyModifiers::NONE);
    }

    fn key_mod(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let ev = KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
        };
        if let Some(msg) = input::key_message(ev, &self.model) {
            let cmds = update(&mut self.model, msg);
            self.world.execute_commands(&mut self.model, cmds);
            self.world.observe_model(&self.model);
        }
        self.render();
    }

    fn type_str(&mut self, text: &str) {
        for ch in text.chars() {
            self.key(KeyCode::Char(ch));
        }
    }

    fn render(&mut self) {
        self.terminal
            .draw(|frame| {
                let _ = view::draw(frame, &mut self.model);
            })
            .expect("render frame");
    }

    fn state(&self) -> WorkstationState {
        evaluate(&self.world, &self.model)
    }
}

#[test]
fn case_01_orientation() {
    let mut h = Harness::new("01-orientation");
    assert!(!h.state().all_satisfied);

    // Switch node (`]`), visit 1:Overview (`1`), open palette (`:`), jump to Actors.
    h.key(KeyCode::Char(']'));
    h.key(KeyCode::Char('1'));
    h.key(KeyCode::Char(':'));
    h.type_str("actors");
    h.key(KeyCode::Enter);

    let st = h.state();
    assert!(st.all_satisfied, "case 01 goals failed: {:?}", st.goals);
}

#[test]
fn case_02_quarantine() {
    let mut h = Harness::new("02-quarantine");
    assert!(!h.state().all_satisfied);

    // Open 2:Actors, cycle filter `f` 3 times (All -> Queued -> Stuck -> Quarantined).
    h.key(KeyCode::Char('2'));
    h.key(KeyCode::Char('f'));
    h.key(KeyCode::Char('f'));
    h.key(KeyCode::Char('f'));
    assert_eq!(h.model.selected_actor_key().as_deref(), Some("order-bad"));

    // Export Rust reproducer (`x`), close (`Esc`), unquarantine (`U`).
    h.key(KeyCode::Char('x'));
    h.key(KeyCode::Esc);
    h.key_mod(KeyCode::Char('U'), KeyModifiers::SHIFT);

    let st = h.state();
    assert!(st.all_satisfied, "case 02 goals failed: {:?}", st.goals);
}

#[test]
fn case_03_state_wait_inject() {
    let mut h = Harness::new("03-state-wait-inject");
    assert!(!h.state().all_satisfied);

    // order-stuck has mailbox_len=5 so it sorts first on Queue sort.
    assert_eq!(h.model.selected_actor_key().as_deref(), Some("order-stuck"));

    // Cancel wait (`c`), open inline JSON StateEditor (`p`), save (`Ctrl+S`), inject (`i` -> Enter).
    h.key(KeyCode::Char('c'));
    h.key(KeyCode::Char('p'));
    h.key_mod(KeyCode::Char('s'), KeyModifiers::CONTROL);
    h.key(KeyCode::Char('i'));
    h.key(KeyCode::Enter);

    let st = h.state();
    assert!(st.all_satisfied, "case 03 goals failed: {:?}", st.goals);
}

#[test]
fn case_04_unknown_outbox() {
    let mut h = Harness::new("04-unknown-outbox");
    assert!(!h.state().all_satisfied);

    // Open 4:Durable, open Reconcile (`r`), confirm default `ConfirmDelivered` (`Enter`).
    h.key(KeyCode::Char('4'));
    h.key(KeyCode::Char('r'));
    h.key(KeyCode::Enter);

    let st = h.state();
    assert!(st.all_satisfied, "case 04 goals failed: {:?}", st.goals);
}

#[test]
fn case_05_exhausted_gap() {
    let mut h = Harness::new("05-exhausted-gap");
    assert!(!h.state().all_satisfied);

    // Starts on 4:Durable. Tab to Exhausted Inboxes, press `y` to retry head, Tab to Subscriptions.
    h.key(KeyCode::Tab);
    h.key(KeyCode::Char('y'));
    h.key(KeyCode::Tab);

    let st = h.state();
    assert!(st.all_satisfied, "case 05 goals failed: {:?}", st.goals);
}

#[test]
fn case_06_routes_tap() {
    let mut h = Harness::new("06-routes-tap");
    assert!(!h.state().all_satisfied);

    // Starts on 3:Routes. Sort heatmap by errors (`s`), switch to 6:Live Tap (`6`), filter `/fail`.
    h.key(KeyCode::Char('s'));
    h.key(KeyCode::Char('6'));
    h.key(KeyCode::Char('/'));
    h.type_str("fail");
    h.key(KeyCode::Enter);

    let st = h.state();
    assert!(st.all_satisfied, "case 06 goals failed: {:?}", st.goals);
}

#[test]
fn case_07_partition_quorum() {
    let mut h = Harness::new("07-partition-quorum");
    assert!(!h.state().all_satisfied);
    assert!(
        h.world.shard_last_slot(0, 1) > h.world.shard_last_slot(0, 3),
        "node-3 must lag behind node-1 initially"
    );

    // Switch node-1 -> node-2 -> node-3 (`]` twice), trigger sync (`S`).
    h.key(KeyCode::Char(']'));
    h.key(KeyCode::Char(']'));
    assert_eq!(h.state().active_node, "node-3");
    h.key_mod(KeyCode::Char('S'), KeyModifiers::SHIFT);

    let st = h.state();
    assert!(st.all_satisfied, "case 07 goals failed: {:?}", st.goals);
    assert_eq!(
        h.world.shard_last_slot(0, 1),
        h.world.shard_last_slot(0, 3),
        "shard 0 slots must converge after sync"
    );
}

#[test]
fn case_08_wal_drain_reconfig() {
    let mut h = Harness::new("08-wal-drain-reconfig");
    assert!(!h.state().all_satisfied);

    // 1. Compact shard 0 on node-1 (`C` -> `y`).
    h.key_mod(KeyCode::Char('C'), KeyModifiers::SHIFT);
    h.key(KeyCode::Char('y'));
    assert!(h.world.shard_base_slot(0, 1) > 0);

    // 2. Switch to node-3 (`]` twice) and drain (`D` -> `y`).
    h.key(KeyCode::Char(']'));
    h.key(KeyCode::Char(']'));
    h.key_mod(KeyCode::Char('D'), KeyModifiers::SHIFT);
    h.key(KeyCode::Char('y'));
    assert!(h.world.drained_nodes.contains(&3));

    // 3. Return to node-1 (`[` twice), open Reconfigure Voters (`V`), clear buffer & enter `1, 2, 4`.
    h.key(KeyCode::Char('['));
    h.key(KeyCode::Char('['));
    h.key_mod(KeyCode::Char('V'), KeyModifiers::SHIFT);
    for _ in 0..16 {
        h.key(KeyCode::Backspace);
    }
    h.type_str("1, 2, 4");
    h.key(KeyCode::Enter);
    h.key(KeyCode::Char('y'));
    assert_eq!(h.world.shard_voters(0, 1), vec![1, 2, 4]);

    // 4. Open Cluster Reproducer (`x`).
    h.key(KeyCode::Char('x'));

    let st = h.state();
    assert!(st.all_satisfied, "case 08 goals failed: {:?}", st.goals);
}

#[test]
fn case_09_agents_channels() {
    let mut h = Harness::new("09-agents-channels");
    assert!(!h.state().all_satisfied);

    // Starts on 7:Agents. Approve pending HITL (`a` -> `y`), then inspect 8:Channels (`8`).
    h.key(KeyCode::Char('a'));
    h.key(KeyCode::Char('y'));
    h.key(KeyCode::Char('8'));

    let st = h.state();
    assert!(st.all_satisfied, "case 09 goals failed: {:?}", st.goals);
}

#[test]
fn case_10_prod_cascade() {
    let mut h = Harness::new("10-prod-cascade");
    assert!(!h.state().all_satisfied);

    // 1. 2:Actors -> order-vip sorts first (mailbox_len=6) -> Unquarantine (`U`).
    h.key(KeyCode::Char('2'));
    assert_eq!(h.model.selected_actor_key().as_deref(), Some("order-vip"));
    h.key_mod(KeyCode::Char('U'), KeyModifiers::SHIFT);

    // 2. 4:Durable -> Reconcile Unknown (`r` -> Enter).
    h.key(KeyCode::Char('4'));
    h.key(KeyCode::Char('r'));
    h.key(KeyCode::Enter);

    // 3. 5:Cluster -> switch to node-3 (`]` twice) -> Sync (`S`).
    h.key(KeyCode::Char('5'));
    h.key(KeyCode::Char(']'));
    h.key(KeyCode::Char(']'));
    h.key_mod(KeyCode::Char('S'), KeyModifiers::SHIFT);

    // 4. 7:Agents -> approve HITL (`a` -> `y`).
    h.key(KeyCode::Char('7'));
    h.key(KeyCode::Char('a'));
    h.key(KeyCode::Char('y'));

    let st = h.state();
    assert!(st.all_satisfied, "case 10 goals failed: {:?}", st.goals);
}

#[test]
fn sandbox_chaos_lab_actions_and_ticks_stay_stable() {
    let mut h = Harness::new("sandbox");
    for action in [
        "split",
        "heal",
        "crash_node",
        "restart_node",
        "drop_packet",
        "delay_packet",
        "fail_disk",
        "actor_panic",
        "mailbox_burst",
        "inject_unknown",
    ] {
        let msg = h.world.trigger_chaos(action, &mut h.model);
        assert!(!msg.is_empty(), "empty message for chaos action {action}");
        h.world.tick(&mut h.model);
        h.render();
    }
    assert!(
        !h.world
            .durable
            .durable_diagnostics()
            .unknown_effects
            .is_empty()
    );
}
