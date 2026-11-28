//! S1 收口：服务解析、重启策略、退避与熔断边界。
use super::*;

macro_rules! case {
    ($name:ident, $body:block) => {
        #[test]
        fn $name() $body
    };
}

case!(parse_missing_both, {
        assert_eq!(parse_unit(b"").err(), Some(ParseErr::Missing));
    });
case!(parse_missing_exec, {
        assert_eq!(parse_unit(b"name=a\n").err(), Some(ParseErr::Missing));
    });
case!(parse_missing_name, {
        assert_eq!(parse_unit(b"exec=/A\n").err(), Some(ParseErr::Missing));
    });
case!(parse_no_equals, {
        assert_eq!(parse_unit(b"name=a\nexec=/A\nbogus\n").err(), Some(ParseErr::NoEquals));
    });
case!(parse_unknown, {
        assert_eq!(parse_unit(b"name=a\nexec=/A\nbogus=1\n").err(), Some(ParseErr::UnknownKey));
    });
case!(parse_duplicate, {
        assert_eq!(parse_unit(b"name=a\nexec=/A\nname=b\n").err(), Some(ParseErr::DupKey));
    });
case!(parse_bad_restart, {
        assert_eq!(parse_unit(b"name=a\nexec=/A\nrestart=sometimes\n").err(), Some(ParseErr::BadValue));
    });
case!(parse_bad_number, {
        assert_eq!(parse_unit(b"name=a\nexec=/A\nmax_per_minute=x\n").err(), Some(ParseErr::BadNumber));
    });
case!(parse_too_many, {
        assert_eq!(parse_unit(b"name=a\nexec=/A\nmax_per_minute=17\n").err(), Some(ParseErr::TooManyPerMinute));
    });
case!(parse_nul, {
        assert_eq!(parse_unit(b"name=a\0b\nexec=/A\n").err(), Some(ParseErr::BadBytes));
    });
case!(breaker_max_00, {
        let mut u = Unit::blank();
        u.max_per_minute = 0;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..0 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 0 as u64), Action::MarkFailed);
    });
case!(breaker_max_01, {
        let mut u = Unit::blank();
        u.max_per_minute = 1;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..1 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 1 as u64), Action::MarkFailed);
    });
case!(breaker_max_02, {
        let mut u = Unit::blank();
        u.max_per_minute = 2;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..2 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 2 as u64), Action::MarkFailed);
    });
case!(breaker_max_03, {
        let mut u = Unit::blank();
        u.max_per_minute = 3;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..3 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 3 as u64), Action::MarkFailed);
    });
case!(breaker_max_04, {
        let mut u = Unit::blank();
        u.max_per_minute = 4;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..4 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 4 as u64), Action::MarkFailed);
    });
case!(breaker_max_05, {
        let mut u = Unit::blank();
        u.max_per_minute = 5;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..5 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 5 as u64), Action::MarkFailed);
    });
case!(breaker_max_06, {
        let mut u = Unit::blank();
        u.max_per_minute = 6;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..6 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 6 as u64), Action::MarkFailed);
    });
case!(breaker_max_07, {
        let mut u = Unit::blank();
        u.max_per_minute = 7;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..7 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 7 as u64), Action::MarkFailed);
    });
case!(breaker_max_08, {
        let mut u = Unit::blank();
        u.max_per_minute = 8;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..8 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 8 as u64), Action::MarkFailed);
    });
case!(breaker_max_09, {
        let mut u = Unit::blank();
        u.max_per_minute = 9;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..9 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 9 as u64), Action::MarkFailed);
    });
case!(breaker_max_10, {
        let mut u = Unit::blank();
        u.max_per_minute = 10;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..10 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 10 as u64), Action::MarkFailed);
    });
case!(breaker_max_11, {
        let mut u = Unit::blank();
        u.max_per_minute = 11;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..11 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 11 as u64), Action::MarkFailed);
    });
case!(breaker_max_12, {
        let mut u = Unit::blank();
        u.max_per_minute = 12;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..12 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 12 as u64), Action::MarkFailed);
    });
case!(breaker_max_13, {
        let mut u = Unit::blank();
        u.max_per_minute = 13;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..13 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 13 as u64), Action::MarkFailed);
    });
case!(breaker_max_14, {
        let mut u = Unit::blank();
        u.max_per_minute = 14;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..14 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 14 as u64), Action::MarkFailed);
    });
case!(breaker_max_15, {
        let mut u = Unit::blank();
        u.max_per_minute = 15;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..15 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 15 as u64), Action::MarkFailed);
    });
case!(breaker_max_16, {
        let mut u = Unit::blank();
        u.max_per_minute = 16;
        u.restart = Restart::Always;
        u.backoff_len = 1;
        u.backoff[0] = 1;
        let mut b = Breaker::new();
        for i in 0..16 { assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, i as u64), Action::RestartAfter(1)); }
        assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 16 as u64), Action::MarkFailed);
    });
case!(policy_00, {
        let mut u = Unit::blank();
        u.restart = Restart::Never;
        u.max_per_minute = 5;
        u.backoff_len = 1;
        u.backoff[0] = 10;
        let mut b = Breaker::new();
        assert_eq!(matches!(on_exit(&u, &mut b, 0, Exit::Failed, 0), Action::RestartAfter(_)), false);
    });
case!(policy_01, {
        let mut u = Unit::blank();
        u.restart = Restart::Never;
        u.max_per_minute = 5;
        u.backoff_len = 1;
        u.backoff[0] = 10;
        let mut b = Breaker::new();
        assert_eq!(matches!(on_exit(&u, &mut b, 0, Exit::Clean, 0), Action::RestartAfter(_)), false);
    });
case!(policy_02, {
        let mut u = Unit::blank();
        u.restart = Restart::OnFailure;
        u.max_per_minute = 5;
        u.backoff_len = 1;
        u.backoff[0] = 10;
        let mut b = Breaker::new();
        assert_eq!(matches!(on_exit(&u, &mut b, 0, Exit::Failed, 0), Action::RestartAfter(_)), true);
    });
case!(policy_03, {
        let mut u = Unit::blank();
        u.restart = Restart::OnFailure;
        u.max_per_minute = 5;
        u.backoff_len = 1;
        u.backoff[0] = 10;
        let mut b = Breaker::new();
        assert_eq!(matches!(on_exit(&u, &mut b, 0, Exit::Clean, 0), Action::RestartAfter(_)), false);
    });
case!(policy_04, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 1;
        u.backoff[0] = 10;
        let mut b = Breaker::new();
        assert_eq!(matches!(on_exit(&u, &mut b, 0, Exit::Failed, 0), Action::RestartAfter(_)), true);
    });
case!(policy_05, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 1;
        u.backoff[0] = 10;
        let mut b = Breaker::new();
        assert_eq!(matches!(on_exit(&u, &mut b, 0, Exit::Clean, 0), Action::RestartAfter(_)), true);
    });
case!(backoff_len_00, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 0;
        for i in 0..0 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (0-1) as u32, Exit::Failed, 0);
        if 0 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(0 * 100)); }
    });
case!(backoff_len_01, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 1;
        for i in 0..1 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (1-1) as u32, Exit::Failed, 0);
        if 1 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(1 * 100)); }
    });
case!(backoff_len_02, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 2;
        for i in 0..2 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (2-1) as u32, Exit::Failed, 0);
        if 2 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(2 * 100)); }
    });
case!(backoff_len_03, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 3;
        for i in 0..3 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (3-1) as u32, Exit::Failed, 0);
        if 3 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(3 * 100)); }
    });
case!(backoff_len_04, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 4;
        for i in 0..4 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (4-1) as u32, Exit::Failed, 0);
        if 4 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(4 * 100)); }
    });
case!(backoff_len_05, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 5;
        for i in 0..5 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (5-1) as u32, Exit::Failed, 0);
        if 5 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(5 * 100)); }
    });
case!(backoff_len_06, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 6;
        for i in 0..6 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (6-1) as u32, Exit::Failed, 0);
        if 6 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(6 * 100)); }
    });
case!(backoff_len_07, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 7;
        for i in 0..7 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (7-1) as u32, Exit::Failed, 0);
        if 7 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(7 * 100)); }
    });
case!(backoff_len_08, {
        let mut u = Unit::blank();
        u.restart = Restart::Always;
        u.max_per_minute = 5;
        u.backoff_len = 8;
        for i in 0..8 { u.backoff[i] = (i as u32 + 1) * 100; }
        let mut b = Breaker::new();
        let got = on_exit(&u, &mut b, (8-1) as u32, Exit::Failed, 0);
        if 8 == 0 { assert_eq!(got, Action::None); }
        else { assert_eq!(got, Action::RestartAfter(8 * 100)); }
    });
case!(breaker_window_edge, {
    let mut u = Unit::blank();
    u.restart = Restart::Always;
    u.max_per_minute = 1;
    u.backoff_len = 1;
    u.backoff[0] = 1;
    let mut b = Breaker::new();
    assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, 0), Action::RestartAfter(1));
    assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, WINDOW_MS), Action::RestartAfter(1));
    assert_eq!(on_exit(&u, &mut b, 0, Exit::Failed, WINDOW_MS - 1), Action::MarkFailed);
});
