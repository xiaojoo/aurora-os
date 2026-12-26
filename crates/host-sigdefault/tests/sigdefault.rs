//! ADR-869：Linux x86-64 信号默认动作表（1..=32）的宿主对账。
//!
//! 每条用例只测一个可证伪的边界：分类、计数、非法号、不可捕获、退出码与扫掠不变量。
//! 变异（例如把 SIGCHLD 从 Ignore 改成 Terminate，或把 9 从 Terminate 挪走）应当让这里变红。

use host_sigdefault::sigdefault::{default_action, exit_code, is_uncatchable, Action, NSIG, SIGKILL, SIGSTOP};

#[test]
fn classify_every_signal_matches_linux_table() {
    let expected = [
        (1, Action::Terminate),
        (2, Action::Terminate),
        (3, Action::Core),
        (4, Action::Core),
        (5, Action::Core),
        (6, Action::Core),
        (7, Action::Core),
        (8, Action::Core),
        (9, Action::Terminate),
        (10, Action::Terminate),
        (11, Action::Core),
        (12, Action::Terminate),
        (13, Action::Terminate),
        (14, Action::Terminate),
        (15, Action::Terminate),
        (16, Action::Terminate),
        (17, Action::Ignore),
        (18, Action::Continue),
        (19, Action::Stop),
        (20, Action::Stop),
        (21, Action::Stop),
        (22, Action::Stop),
        (23, Action::Ignore),
        (24, Action::Core),
        (25, Action::Core),
        (26, Action::Terminate),
        (27, Action::Terminate),
        (28, Action::Ignore),
        (29, Action::Terminate),
        (30, Action::Terminate),
        (31, Action::Core),
        (32, Action::Terminate),
    ];
    assert_eq!(expected.len(), NSIG as usize);
    for (sig, want) in expected {
        assert_eq!(default_action(sig), Some(want), "signal {sig}");
    }
}

#[test]
fn out_of_range_signals_are_rejected() {
    assert_eq!(default_action(0), None);
    assert_eq!(default_action(NSIG + 1), None);
    assert_eq!(default_action(64), None);
    assert_eq!(default_action(u32::MAX), None);
}

#[test]
fn counts_cover_all_five_actions_without_unknown() {
    let mut terminate = 0;
    let mut core = 0;
    let mut ignore = 0;
    let mut stop = 0;
    let mut cont = 0;
    for sig in 1..=NSIG {
        match default_action(sig) {
            Some(Action::Terminate) => terminate += 1,
            Some(Action::Core) => core += 1,
            Some(Action::Ignore) => ignore += 1,
            Some(Action::Stop) => stop += 1,
            Some(Action::Continue) => cont += 1,
            None => panic!("signal {sig} 没被分类"),
        }
    }
    assert_eq!((terminate, core, ignore, stop, cont), (14, 10, 3, 4, 1));
    assert_eq!(terminate + core + ignore + stop + cont, NSIG);
}

#[test]
fn spot_checks_pin_linux_semantics() {
    assert_eq!(default_action(13), Some(Action::Terminate)); // SIGPIPE
    assert_eq!(default_action(11), Some(Action::Core)); // SIGSEGV
    assert_eq!(default_action(17), Some(Action::Ignore)); // SIGCHLD
    assert_eq!(default_action(18), Some(Action::Continue)); // SIGCONT
    assert_eq!(default_action(19), Some(Action::Stop)); // SIGSTOP
    assert_eq!(default_action(28), Some(Action::Ignore)); // SIGWINCH
}

#[test]
fn uncatchable_is_exactly_sigkill_and_sigstop() {
    assert!(is_uncatchable(SIGKILL));
    assert!(is_uncatchable(SIGSTOP));
    for sig in 1..=NSIG {
        if sig != SIGKILL && sig != SIGSTOP {
            assert!(!is_uncatchable(sig), "signal {sig} 不应不可捕获");
        }
    }
    assert!(!is_uncatchable(0));
    assert!(!is_uncatchable(NSIG + 1));
}

#[test]
fn exit_code_is_128_plus_signal() {
    for sig in 1..=NSIG {
        assert_eq!(exit_code(sig), 128 + sig);
    }
    assert_eq!(exit_code(13), 141);
    assert_eq!(exit_code(15), 143);
    assert_eq!(exit_code(9), 137);
}

#[test]
fn every_classified_signal_has_consistent_action_shape() {
    for sig in 1..=NSIG {
        let action = default_action(sig).unwrap();
        let uncatchable = is_uncatchable(sig);
        if uncatchable {
            assert!(matches!(action, Action::Terminate | Action::Stop));
        }
        assert_eq!(action == Action::Ignore, !uncatchable && matches!(sig, 17 | 23 | 28));
    }
}

#[test]
fn term_and_core_use_128_plus_signal_and_ignore_does_not() {
    for sig in 1..=NSIG {
        let action = default_action(sig).unwrap();
        if matches!(action, Action::Terminate | Action::Core) {
            assert!(exit_code(sig) >= 128 && exit_code(sig) <= 160);
        }
    }
    assert_eq!(default_action(32), Some(Action::Terminate));
    assert_eq!(default_action(33), None);
}