//! Multiple partitions running on the same hosts and virtual clock.

use relega_cluster::sim::Network;
use relega_cluster::{Action, ChatKey, Command};

#[test]
fn one_crash_affects_all_three_shards_on_a_host_in_a_hundred_node_ring() {
    let groups: Vec<_> = (0..100)
        .map(|i| [i, (i + 1) % 100, (i + 2) % 100])
        .collect();
    let mut net = Network::partitioned(groups.iter().copied(), 8, 2);
    let affected = [98, 99, 0];
    for shard in affected {
        net.propose(shard, 0, Command::Barrier);
    }
    // All three initial writes are pending on the same host when it crashes.
    net.crash(0);
    for shard in affected {
        assert!(net.replica(shard, 0).is_none());
    }
    // Every shard still has a quorum. Use a distinct payload per shard so
    // accidentally crossing packets or write completions would corrupt the log.
    let command = |node: u64| Command::Admit {
        key: ChatKey { bot: 1, chat: 2 },
        update_id: 1,
        payload: node.to_le_bytes().to_vec(),
    };
    for (shard, &[first, second, _]) in groups.iter().enumerate() {
        let proposer = if first == 0 { second } else { first };
        net.propose(shard, proposer, command(first));
    }
    assert!(net.run(10_000));
    let results = net.take_observations();
    assert_eq!(results.len(), 297);
    for (shard, worker, action) in results {
        assert_ne!(worker.node, 0);
        assert!(
            matches!(action, Action::Applied { slot: 1, command: value, .. }
            if value == command(groups[shard][0]))
        );
    }

    let restarted = net.restart(0);
    assert_eq!(restarted.boot, 2);
    for shard in affected {
        assert_eq!(
            net.replica(shard, 0).expect("restarted").worker(),
            restarted
        );
        assert!(net.disk(shard, 0).log().is_empty());
        net.sync(shard, 0);
    }
    assert!(net.run(1000));
    for (shard, &members) in groups.iter().enumerate() {
        for node in members {
            assert_eq!(net.disk(shard, node).log(), &[command(members[0])]);
        }
    }
}

#[test]
fn opposite_sides_of_a_cut_hold_majorities_for_different_shards() {
    let mut net = Network::partitioned([[1, 2, 3], [2, 3, 4]], 8, 2);
    net.split(&[1, 2]);
    net.propose(0, 2, Command::Barrier);
    net.propose(1, 3, Command::Barrier);
    assert!(net.run(200));
    for (shard, majority, isolated) in [(0, [1, 2], 3), (1, [3, 4], 2)] {
        assert!(net.disk(shard, isolated).log().is_empty());
        for voter in majority {
            assert_eq!(net.disk(shard, voter).log(), &[Command::Barrier]);
        }
    }
    net.heal();
    net.sync(0, 3);
    net.sync(1, 2);
    assert!(net.run(100));
    assert_eq!(net.disk(0, 3).log(), &[Command::Barrier]);
    assert_eq!(net.disk(1, 2).log(), &[Command::Barrier]);
}
