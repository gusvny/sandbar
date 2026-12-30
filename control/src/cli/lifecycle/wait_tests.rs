use std::sync::Mutex;
use std::time::Duration;

use super::test_listener::{
    a_data_dir, a_process_holding, a_process_on, lsof_names_the_holder_of_a_port_a_child_holds, release, this_host_names_where_a_process_works, unmeasured,
};
use super::{OWN_LEAVING_WAIT, port_free_of_strangers, port_not_held_by_others};
use crate::cli::paths::Paths;
use crate::cli::procs;

const LEAVES_AFTER: Duration = Duration::from_secs(3);

fn up_waits_for_a_leaving_process_of(p: &Paths) {
    let home = p.home.clone();
    let mut leaving = a_process_holding(Some(&home));
    let port = leaving.port;
    let holder = leaving.pid();
    assert_eq!(procs::listener_on(port).map(|(pid, _)| pid), Some(holder), "lsof names the child holding the port");
    assert!(procs::is_ours_pid(holder, &home), "the data directory knows its process, which has no record");
    let began = std::time::Instant::now();
    leaving.release_after(LEAVES_AFTER);
    let waited = port_not_held_by_others(p, "serve", port);
    let waited_for = began.elapsed();
    assert!(waited.is_ok(), "a process of the data directory {} that has no record and is leaving is waited for, not refused: {waited:?}", home.display());
    assert!(waited_for >= LEAVES_AFTER, "up went on before the leaving process let its port go: {waited_for:?}");
    assert!(procs::listener_on(port).is_none(), "up goes on only once the port is free");
}

#[test]
fn a_holder_known_to_be_ours_is_read_once_while_it_holds_its_port() {
    const TEST: &str = "cli::lifecycle::wait_tests::a_holder_known_to_be_ours_is_read_once_while_it_holds_its_port";
    if !lsof_names_the_holder_of_a_port_a_child_holds() {
        unmeasured(TEST, "this host's lsof names no holder of a port a child holds, so the reading cannot be measured here");
        return;
    }
    let p = a_data_dir("up-read-once");
    let mut leaving = a_process_holding(Some(&p.home));
    let port = leaving.port;
    let leaving_pid = leaving.pid();
    let stdin = leaving.releaser();
    let readings = std::sync::atomic::AtomicUsize::new(0);
    let waited = port_free_of_strangers("serve", port, OWN_LEAVING_WAIT, |pid| {
        let first = readings.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        release(&stdin);
        first && pid == leaving_pid
    });
    assert!(waited.is_ok(), "the holder was read as ours once; a reading that fails on a later poll is never asked for: {waited:?}");
    assert_eq!(readings.load(std::sync::atomic::Ordering::SeqCst), 1, "a process is read once while it holds the port: what it is does not change, and a reading taken again under load can fail");
    assert!(procs::listener_on(port).is_none(), "up goes on only once the port is free");
    let _ = std::fs::remove_dir_all(p.home.parent().unwrap());
}

#[test]
fn a_holder_that_let_its_port_go_while_it_was_read_is_neither_waited_for_nor_refused() {
    const TEST: &str = "cli::lifecycle::wait_tests::a_holder_that_let_its_port_go_while_it_was_read_is_neither_waited_for_nor_refused";
    if !lsof_names_the_holder_of_a_port_a_child_holds() {
        unmeasured(TEST, "this host's lsof names no holder of a port a child holds, so the reading cannot be measured here");
        return;
    }
    let p = a_data_dir("up-left-while-read");
    let mut leaving = a_process_holding(Some(&p.home));
    let port = leaving.port;
    let leaving_pid = leaving.pid();
    let stdin = leaving.releaser();
    let waited = port_free_of_strangers("serve", port, OWN_LEAVING_WAIT, |pid| {
        assert_eq!(pid, leaving_pid, "the holder read is the holder lsof named");
        release(&stdin);
        assert!(procs::wait_port(port, false, Duration::from_secs(30)), "the child let its port go");
        false
    });
    assert!(waited.is_ok(), "a holder that is gone by the time it is read is nobody's to refuse: {waited:?}");
    let _ = std::fs::remove_dir_all(p.home.parent().unwrap());
}

#[test]
fn a_stranger_whose_port_another_process_took_is_refused_under_the_name_of_the_one_holding_it_now() {
    const TEST: &str = "cli::lifecycle::wait_tests::a_stranger_whose_port_another_process_took_is_refused_under_the_name_of_the_one_holding_it_now";
    if !lsof_names_the_holder_of_a_port_a_child_holds() {
        unmeasured(TEST, "this host's lsof names no holder of a port a child holds, so the reading cannot be measured here");
        return;
    }
    let p = a_data_dir("up-another-took-the-port");
    let mut first = a_process_holding(None);
    let port = first.port;
    let first_pid = first.pid();
    let (_, first_name) = procs::listener_on(port).expect("lsof names the first holder");
    let stdin = first.releaser();
    let taker = Mutex::new(None);
    let refused = port_free_of_strangers("serve", port, OWN_LEAVING_WAIT, |pid| {
        assert_eq!(pid, first_pid, "the holder read is the holder lsof named");
        release(&stdin);
        assert!(procs::wait_port(port, false, Duration::from_secs(30)), "the first holder let its port go");
        *taker.lock().unwrap() = Some(a_process_on(port, None));
        false
    })
    .expect_err("a port another process took is refused, not started on");
    let taker_pid = taker.lock().unwrap().as_ref().unwrap().pid();
    let (_, taker_name) = procs::listener_on(port).expect("lsof names the holder now");
    assert_eq!(
        refused.to_string(),
        format!("serve: port {port} is held by pid {taker_pid} ({taker_name}); pid {first_pid} ({first_name}) let it go while it was being read; not starting a second one")
    );
    assert!(procs::listener_on(port).is_some(), "the holder now keeps its port: up refused without stopping it");
    let _ = std::fs::remove_dir_all(p.home.parent().unwrap());
}

#[test]
fn up_waits_for_a_process_of_this_data_directory_to_leave_its_port_and_refuses_a_stranger_at_once() {
    const TEST: &str = "cli::lifecycle::wait_tests::up_waits_for_a_process_of_this_data_directory_to_leave_its_port_and_refuses_a_stranger_at_once";
    if !lsof_names_the_holder_of_a_port_a_child_holds() {
        unmeasured(TEST, "this host's lsof names no holder of a port a child holds, so neither the wait nor the two refusals can be measured here; ./verify.sh --process-table runs this test where it can");
        return;
    }
    if !this_host_names_where_a_process_works() {
        unmeasured(TEST, "this host names no working directory of a process, which is how up knows a process of its data directory; with only an environment that ps may or may not read that day, the wait would pass or fail by what ps saw, not by the code");
        return;
    }
    for tag in ["up-own-leaving", "up own leaving"] {
        let p = a_data_dir(tag);
        assert_eq!(p.home.to_string_lossy().contains(' '), tag.contains(' '), "the second data directory's path holds whitespace, as the default one does");
        up_waits_for_a_leaving_process_of(&p);
        let _ = std::fs::remove_dir_all(p.home.parent().unwrap());
    }

    let p = a_data_dir("up-own-leaving");
    let home = p.home.clone();
    let stranger = a_process_holding(None);
    let port = stranger.port;
    let (holder, name) = procs::listener_on(port).expect("lsof names the child holding the port");
    assert_eq!(holder, stranger.pid());
    let began = std::time::Instant::now();
    let refused = port_not_held_by_others(&p, "serve", port).expect_err("a stranger's process on the port is refused as before");
    let refused_after = began.elapsed();
    assert_eq!(refused.to_string(), format!("serve: port {port} is held by pid {holder} ({name}); not started by sandbar; not starting a second one"));
    assert!(refused_after < OWN_LEAVING_WAIT, "a stranger is refused without the wait a leaving process of this data directory gets ({refused_after:?}), not waited for");
    assert!(procs::listener_on(port).is_some(), "the stranger still holds the port: up refused without waiting for it to leave");

    let staying = a_process_holding(Some(&home));
    let port = staying.port;
    let (holder, name) = procs::listener_on(port).expect("lsof names the child holding the port");
    assert_eq!(holder, staying.pid());
    let began = std::time::Instant::now();
    let refused = port_free_of_strangers("serve", port, Duration::from_secs(1), |pid| procs::is_ours_pid(pid, &home))
        .expect_err("a process of this data directory that does not leave is refused once the wait is over");
    let refused_after = began.elapsed();
    assert_eq!(
        refused.to_string(),
        format!("serve: port {port} is still held by pid {holder} ({name}) after waiting 1 s for it to leave; it belongs to this data directory but has no record; run `sandbar down` first; not starting a second one")
    );
    assert!(refused_after >= Duration::from_secs(1), "the refusal comes once the wait is over, not before: {refused_after:?}");
    assert!(procs::listener_on(port).is_some(), "the process of the data directory still holds its port: up refused without stopping it");
    let _ = std::fs::remove_dir_all(p.home.parent().unwrap());
}
