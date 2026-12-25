use super::*;

#[test]
fn resource_limits_are_strict_independent_and_combined_if_due_together() {
    let mut feed = Feed::new();
    let now = Instant::now();
    assert!(feed.configure(true, false));
    for (cpu, memory) in [
        (None, None),
        (Some(90.), Some(85.)),
        (Some(f64::NAN), Some(101.)),
    ] {
        feed.observe(now, 4, cpu, memory);
    }
    assert!(feed.recent(now).is_empty());
    feed.observe(now, 4, Some(91.), None);
    assert_eq!(feed.take(now, 4).unwrap().notice, Notice::Cpu);
    let later = now + Duration::from_secs(5);
    feed.observe(later, 4, Some(93.), Some(86.));
    assert_eq!(feed.take(later, 4).unwrap().notice, Notice::Memory);
    feed.observe(later, 4, Some(96.), Some(90.));
    assert!(feed.take(later, 4).is_none());
    let due = later + COOLDOWN;
    feed.observe(due, 4, Some(99.), Some(99.));
    assert_eq!(feed.take(due, 4).unwrap().notice, Notice::Both);
    assert_eq!(feed.recent(due).len(), 3);
}

#[test]
fn disabled_muted_stale_and_interrupted_requests_never_replay() {
    let now = Instant::now();
    let mut feed = Feed::new();
    feed.post(now, 1, Notice::Started);
    feed.configure(true, true);
    feed.post(now, 1, Notice::Paused);
    feed.configure(true, false);
    assert!(feed.take(now, 1).is_none());
    feed.post(now, 1, Notice::Limited);
    assert_eq!(feed.recent(now)[0].delivery, Delivery::Pending);
    assert!(feed.take(now, 2).is_none());
    assert_eq!(feed.recent(now)[0].delivery, Delivery::Local);
    feed.post(now, 2, Notice::Denied);
    assert!(feed.take(now + FRESH, 2).is_none());
    feed.post(now, 2, Notice::Expired);
    let request = feed.take(now, 2).unwrap();
    assert!(feed.current(request, now, 2, FRESH));
    assert!(!feed.current(request, now, 3, FRESH));
    assert!(!feed.configure(true, false));
    feed.configure(true, true);
    feed.configure(true, false);
    assert!(!feed.current(request, now, 2, FRESH));
    feed.post(now, 2, Notice::Interrupted);
    feed.configure(false, false);
    assert!(feed.take(now, 2).is_none());
}

#[test]
fn newest_service_wins_no_repeat_and_forgetting_invalidates_clicks_and_service_history() {
    let now = Instant::now();
    let mut feed = Feed::new();
    feed.configure(true, false);
    feed.post(now, 3, Notice::Started);
    feed.post(now, 3, Notice::Limited);
    feed.post(now, 3, Notice::Limited);
    feed.observe(now, 3, Some(98.), None);
    let req = feed.take(now, 3).unwrap();
    assert_eq!(req.notice, Notice::Limited);
    feed.result(req, Delivery::Failed);
    let items = feed.recent(now);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].delivery, Delivery::Local);
    assert_eq!(items[1].delivery, Delivery::Failed);
    assert_eq!(items[2].delivery, Delivery::Local);
    assert!(feed.take(now, 3).is_none());
    feed.post(now, 3, Notice::Started);
    assert!(feed.take(now, 3).is_none());
    feed.post(now, 3, Notice::Expired);
    let req = feed.take(now, 3).unwrap();
    feed.forget();
    assert!(!feed.current(req, now, 3, KEEP));
    assert_eq!(feed.recent(now).len(), 1);
    assert_eq!(feed.recent(now)[0].notice, Notice::Cpu);
    assert!(feed.recent(now + KEEP).is_empty());
}

#[test]
fn all_shell_strings_fit_terminated_utf16_fields_and_status_never_promises_display() {
    for item in [
        Notice::Cpu,
        Notice::Memory,
        Notice::Both,
        Notice::Started,
        Notice::Paused,
        Notice::Expired,
        Notice::Denied,
        Notice::Limited,
        Notice::Interrupted,
    ] {
        let (title, body) = item.text();
        assert!((1..64).contains(&title.encode_utf16().count()));
        assert!((1..256).contains(&body.encode_utf16().count()));
        assert!(!title.contains('\0') && !body.contains('\0'));
    }
    for result in [
        Delivery::Pending,
        Delivery::Local,
        Delivery::Unavailable,
        Delivery::Quiet,
        Delivery::Unknown,
        Delivery::Failed,
        Delivery::Submitted,
    ] {
        assert!(!result.label().is_empty());
        assert!(!result.label().contains("已显示"));
    }
}

#[test]
fn rotating_the_feed_does_not_reset_service_cooldowns() {
    let mut feed = Feed::new();
    let now = Instant::now();
    feed.configure(true, false);
    feed.post(now, 1, Notice::Started);
    assert_eq!(feed.take(now, 1).unwrap().notice, Notice::Started);
    for notice in [Notice::Paused, Notice::Started]
        .into_iter()
        .cycle()
        .take(9)
    {
        feed.post(now, 1, notice);
    }
    feed.post(now, 1, Notice::Started);
    assert_eq!(feed.recent(now).len(), 6);
    assert!(feed.take(now, 1).is_none());
    feed.post(now + COOLDOWN, 1, Notice::Started);
    assert!(feed.take(now + COOLDOWN, 1).is_some());
    feed.observe(now + COOLDOWN + KEEP, 1, None, None);
    assert!(feed.items.is_empty());
}

#[test]
fn settings_changed_while_closed_cancels_delivery_until_a_new_local_review() {
    let mut feed = Feed::new();
    let now = Instant::now();
    feed.configure(true, false);
    feed.post(now, 1, Notice::Started);
    let old = feed.take(now, 1).unwrap();
    feed.hold();
    assert!(feed.changed);
    assert!(!feed.current(old, now, 1, KEEP));
    feed.post(now, 1, Notice::Denied);
    assert!(feed.take(now, 1).is_none());
    feed.configure(true, false);
    assert!(!feed.changed);
    assert!(feed.take(now, 1).is_none());
    feed.post(now, 1, Notice::Expired);
    assert!(feed.take(now, 1).is_some());
}
