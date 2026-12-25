use super::*;

fn update(current: &Profile, username: &str, email: &str) -> Result<Edit, EditError> {
    Edit::new(
        current,
        Zeroizing::new(username.into()),
        Zeroizing::new(email.into()),
    )
}

#[test]
fn never_submit_an_unchanged_invalid_or_unknown_address_as_a_deletion() {
    let mut old = Profile {
        id: 7,
        username: "Legacy-name".into(),
        email: Some("local@example.invalid".into()),
        email_known: true,
        avatar: crate::avatar::Current::read(None),
        admin: false,
    };
    let edit = |name, addr| update(&old, name, addr);
    assert!(matches!(
        edit("Legacy-name", "local@example.invalid"),
        Err(EditError::Unchanged)
    ));
    assert!(matches!(
        edit("invalid-name", "local@example.invalid"),
        Err(EditError::Username)
    ));
    assert!(edit("Legacy-name", "").unwrap().clears_email());
    for value in [
        " ",
        "a@example",
        "one@@example.com",
        "one@.x",
        "a@\u{200b}x.dev",
        "a@x.\ny",
        "a@x. ",
        "a@x..dev",
    ] {
        assert!(matches!(edit("Legacy-name", value), Err(EditError::Email)));
    }
    assert!(matches!(
        edit("Legacy-name", &format!("{}@x.dev", "a".repeat(186))),
        Err(EditError::Email)
    ));
    old.email_known = false;
    assert!(matches!(
        update(&old, "Valid", ""),
        Err(EditError::Incomplete)
    ));
}

fn check_before_update(fixture: &Fixture, email: &str) {
    let (get, _) = fixture.receive("GET /api/auth/me", Some("Bearer access"));
    answer(
        get,
        200,
        "",
        &json!({"success":true,"user":{"id":7,"username":"Fixture","email":email}}).to_string(),
    );
}

#[test]
fn a_changed_address_or_cancelled_confirmation_prevents_a_clear() {
    let fixture = Fixture::new();
    let session = signed(&fixture);
    let change = update(&session.profile, "Fixture", "").unwrap();
    let stop = AtomicBool::new(false);
    for (before, expected) in [
        (
            "changed@example.invalid",
            SaveError::Preflight(Fault::NotSent(Error::Conflict)),
        ),
        (
            "local@example.invalid",
            SaveError::Write(Fault::NotSent(Error::Cancelled)),
        ),
    ] {
        thread::scope(|scope| {
            let work = scope.spawn(|| {
                let permit = std::cell::Cell::new(true);
                session
                    .access
                    .save_profile(&change, &stop, || permit.replace(false))
            });
            check_before_update(&fixture, before);
            assert_eq!(work.join().unwrap().err(), Some(expected));
        });
        assert!(fixture.idle());
    }
}

#[test]
fn replacing_a_field_requires_its_reviewed_value_even_when_not_removing_it() {
    let fixture = Fixture::new();
    let session = signed(&fixture);
    let stop = AtomicBool::new(false);
    for (name, address, user) in [
        (
            "Updated",
            "local@example.invalid",
            json!({"id":7, "username":"Elsewhere", "email":"local@example.invalid"}),
        ),
        (
            "Fixture",
            "updated@example.invalid",
            json!({"id":7, "username":"Fixture", "email":"elsewhere@example.invalid"}),
        ),
        (
            "Fixture",
            "updated@example.invalid",
            json!({"id":7, "username":"Fixture", "email":null}),
        ),
        (
            "Fixture",
            "updated@example.invalid",
            json!({"id":7, "username":"Fixture"}),
        ),
    ] {
        let edit = update(&session.profile, name, address).unwrap();
        thread::scope(|scope| {
            let work = scope.spawn(|| session.access.save_profile(&edit, &stop, || true));
            let (get, _) = fixture.receive("GET /api/auth/me", Some("Bearer access"));
            answer(
                get,
                200,
                "",
                &json!({"success":true,"user":user}).to_string(),
            );
            assert_eq!(
                work.join().unwrap().err(),
                Some(SaveError::Preflight(Fault::NotSent(Error::Conflict)))
            );
        });
        assert!(fixture.idle());
    }
    let edit = update(&session.profile, "New", "local@example.invalid").unwrap();
    let mut other = session.profile.clone();
    other.email = None;
    assert!(edit.unchanged_since_review(&other));
    let edit = update(&other, "Fixture", "updated@example.invalid").unwrap();
    assert!(!edit.unchanged_since_review(&session.profile));
    other.email_known = false;
    assert!(!edit.unchanged_since_review(&other));
}

#[test]
fn profile_only_sends_changed_fields_then_checks_the_same_account() {
    let fixture = Fixture::new();
    let session = signed(&fixture);
    let stop = AtomicBool::new(false);
    for (username, email, expected) in [
        (
            "新用户",
            "local@example.invalid",
            json!({"username":"新用户"}),
        ),
        ("Fixture", "", json!({"email":""})),
        (
            "New",
            "new@example.invalid",
            json!({"username":"New","email":"new@example.invalid"}),
        ),
    ] {
        let edit = update(&session.profile, username, email).unwrap();
        thread::scope(|scope| {
            let work = scope.spawn(|| session.access.save_profile(&edit, &stop, || true));
            check_before_update(&fixture, "local@example.invalid");
            let (put, body) = fixture.receive("PUT /api/auth/profile", Some("Bearer access"));
            assert_eq!(body, expected);
            let user = json!({"id":7,"username":username,"email":(!email.is_empty()).then_some(email),"avatar":"https://example.invalid/user.png","role":"user"});
            answer(
                put,
                200,
                "",
                &json!({"success":true,"message":"个人信息已更新","user":user}).to_string(),
            );
            let (get, body) = fixture.receive("GET /api/auth/me", Some("Bearer access"));
            assert!(body.is_null());
            answer(
                get,
                200,
                "",
                &json!({"success":true,"user":user}).to_string(),
            );
            let saved = work.join().unwrap().unwrap();
            assert_eq!(saved.id, 7);
            assert_eq!(saved.username, username);
            assert_eq!(saved.email.as_deref(), (!email.is_empty()).then_some(email));
        });
    }
    assert!(fixture.idle());
}

#[test]
fn incomplete_or_contradictory_receipts_never_confirm_a_clear() {
    let fixture = Fixture::new();
    let session = signed(&fixture);
    let clear = update(&session.profile, "Fixture", "").unwrap();
    let both = update(&session.profile, "Other", "changed@example.invalid").unwrap();
    let stop = AtomicBool::new(false);
    let ack = r#"{"success":true,"message":"个人信息已更新","user":{"id":7,"username":"Fixture","email":null}}"#;
    use SaveError::{Readback, Write};
    for (verify, status, body, expected) in [
        (
            false,
            409,
            r#"{"success":false,"message":"该邮箱已被使用"}"#,
            Write(Fault::Rejected(Refusal::EmailTaken)),
        ),
        (
            false,
            409,
            r#"{"success":false,"message":"该用户名已被使用"}"#,
            Write(Fault::Rejected(Refusal::NameTaken)),
        ),
        (
            false,
            401,
            r#"{"success":false,"message":"该邮箱已被使用"}"#,
            Write(UNKNOWN),
        ),
        (
            false,
            409,
            r#"{"success":false,"message":"该邮箱已被使用","accepted":true}"#,
            Write(UNKNOWN),
        ),
        (
            false,
            401,
            r#"{"success":false,"code":"AUTH_TOKEN_INVALID","message":"invalid"}"#,
            Write(Fault::Rejected(Refusal::AccessInvalid)),
        ),
        (
            false,
            200,
            r#"{"success":true,"message":"无需更新"}"#,
            Write(UNKNOWN),
        ),
        (
            false,
            200,
            r#"{"success":true,"message":"个人信息已更新","user":{"id":8,"username":"Fixture","email":null}}"#,
            Write(UNKNOWN),
        ),
        (
            false,
            200,
            r#"{"success":true,"message":"个人信息已更新","user":{"id":7,"username":"Fixture"}}"#,
            Write(UNKNOWN),
        ),
        (
            false,
            200,
            r#"{"success":true,"message":"个人信息已更新","user":{"id":7,"username":"Fixture","email":"","email":null}}"#,
            Write(UNKNOWN),
        ),
        (
            true,
            200,
            r#"{"success":true,"user":{"id":7,"username":"Fixture"}}"#,
            Readback(UNKNOWN),
        ),
        (
            true,
            200,
            r#"{"success":true,"user":{"id":8,"username":"Fixture","email":null}}"#,
            Readback(UNKNOWN),
        ),
        (
            true,
            200,
            r#"{"success":true,"user":{"id":7,"username":"Fixture","email":"a@example.invalid"}}"#,
            Readback(UNKNOWN),
        ),
        (
            true,
            401,
            r#"{"success":false,"code":"AUTH_TOKEN_EXPIRED","message":"expired"}"#,
            Readback(Fault::Rejected(Refusal::AccessExpired)),
        ),
    ] {
        thread::scope(|scope| {
            let change = if matches!(
                expected,
                Write(Fault::Rejected(Refusal::NameTaken | Refusal::EmailTaken))
            ) {
                &both
            } else {
                &clear
            };
            let work = scope.spawn(|| session.access.save_profile(change, &stop, || true));
            check_before_update(&fixture, "local@example.invalid");
            let (put, _) = fixture.receive("PUT /api/auth/profile", Some("Bearer access"));
            let request = if verify {
                answer(put, 200, "", ack);
                fixture.receive("GET /api/auth/me", Some("Bearer access")).0
            } else {
                put
            };
            answer(request, status, "", body);
            assert_eq!(work.join().unwrap().err(), Some(expected));
        });
        assert!(fixture.idle());
    }
}
