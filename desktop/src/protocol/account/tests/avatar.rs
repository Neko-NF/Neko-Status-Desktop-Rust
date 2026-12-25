use super::*;
use crate::avatar::{Current, Source, Stamp};

fn get(fixture: &Fixture, avatar: Value) {
    let (stream, _) = fixture.receive("GET /api/auth/me", Some("Bearer access"));
    let body = json!({"success":true,"user":{"id":7,"username":"Fixture","avatar": avatar}});
    answer(stream, 200, "", &body.to_string());
}

fn put(fixture: &Fixture, expected: &str, user: Value) {
    let (stream, data) = fixture.receive("PUT /api/auth/profile", Some("Bearer access"));
    assert!(data == json!({"avatar":expected}));
    answer(
        stream,
        200,
        "",
        &json!({"success":true,"message":"个人信息已更新","user":user}).to_string(),
    );
}

#[test]
fn only_final_png_is_sent_and_both_replies_must_acknowledge_it() {
    let fixture = Fixture::new();
    let session = signed(&fixture);
    let preview = Source::sample().preview(Default::default()).unwrap();
    let pixels = preview.pixels_bgra();
    let image = preview.confirm().unwrap();
    let url = image.as_data_url().to_owned();
    assert!(url.len() > 96 * 1024);
    let edit = Edit::avatar(&session.profile, Some(image)).unwrap();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let work = scope.spawn(|| session.access.save_profile(&edit, &stop, || true));
        get(&fixture, Value::Null);
        put(
            &fixture,
            &url,
            json!({"id":7,"username":"Fixture","avatar": url}),
        );
        get(&fixture, json!(url));
        let current = work.join().unwrap().unwrap();
        assert!(current.avatar.pixels() == Some(pixels));
        let clear = Edit::avatar(&current, None).unwrap();
        let (access, signal) = (&session.access, &stop);
        let work = scope.spawn(move || access.save_profile(&clear, signal, || true));
        get(&fixture, json!(url));
        put(
            &fixture,
            "",
            json!({"id":7,"username":"Fixture","avatar":null}),
        );
        get(&fixture, Value::Null);
        let current = work.join().unwrap().unwrap();
        assert!(current.avatar.stamp == Stamp::Empty);
        assert!(current.avatar.pixels().is_none());
    });
    assert!(fixture.idle());
}

#[test]
fn avatar_writes_refuse_stale_missing_invalid_or_foreign_state() {
    let fixture = Fixture::new();
    let mut session = signed(&fixture);
    session.profile.avatar = Current::read(None);
    assert!(matches!(
        Edit::avatar(&session.profile, None),
        Err(EditError::Incomplete)
    ));
    let url = "https://example.invalid/old.png";
    session.profile.avatar = Current::read(Some(Some(url)));
    assert!(session.profile.avatar.pixels().is_none());
    let change = Edit::avatar(&session.profile, None).unwrap();
    let stop = AtomicBool::new(false);
    for mode in 0..6 {
        thread::scope(|scope| {
            let work = scope.spawn(|| {
                let gate = std::cell::Cell::new(true);
                session
                    .access
                    .save_profile(&change, &stop, || mode != 1 || gate.replace(false))
            });
            get(
                &fixture,
                if mode == 0 {
                    json!("other")
                } else {
                    json!(url)
                },
            );
            if mode > 1 {
                let reply = match mode {
                    2 => json!({"id":7,"username":"Fixture"}),
                    3 => json!({"id":7,"username":"Fixture","avatar":""}),
                    4 => json!({"id":8,"username":"Fixture","avatar":null}),
                    _ => json!({"id":7,"username":"Fixture","avatar":null}),
                };
                put(&fixture, "", reply);
                if mode == 5 {
                    get(&fixture, json!(url));
                }
            }
            let expected = match mode {
                0 => SaveError::Preflight(Fault::NotSent(Error::Conflict)),
                1 => SaveError::Write(Fault::NotSent(Error::Cancelled)),
                5 => SaveError::Readback(UNKNOWN),
                _ => SaveError::Write(UNKNOWN),
            };
            assert_eq!(work.join().unwrap().err(), Some(expected));
        });
        assert!(fixture.idle());
    }
}
