//! Integration test for the Flatpak host-gatherer NDJSON protocol.

use std::process::Command;
use tm_core::flatpak::GathererClient;

#[test]
fn gather_stream_emits_valid_ndjson_snapshots() {
    let cli = env!("CARGO_BIN_EXE_tm-cli");
    let mut cmd = Command::new(cli);
    cmd.args(["gather", "--stream", "--interval-ms", "250", "--count", "2"]);

    let mut client = GathererClient::spawn_command(cmd).expect("spawn tm-cli gather");
    let s1 = client.next_snapshot().expect("first snapshot");
    let s2 = client.next_snapshot().expect("second snapshot");
    assert!(s1.ts_ms > 0);
    assert!(s2.ts_ms >= s1.ts_ms);
    assert!(s2.mem.total_bytes > 0);
    assert!(s2.cpu.total_pct.is_some());
    assert!(
        client.next_snapshot().is_none(),
        "stream must end after --count 2"
    );
}
