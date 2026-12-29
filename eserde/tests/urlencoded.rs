#[derive(Debug, eserde::Deserialize, PartialEq, Eq)]
struct Credentials {
    username: String,
    password: String,
    attempts: u8,
}

#[test]
fn collects_multiple_urlencoded_errors() {
    let errors =
        eserde::urlencoded::from_str::<Credentials>("username=alice&attempts=not-a-number")
            .expect_err("the form is invalid");

    assert!(errors
        .iter()
        .any(|error| error.path().unwrap().to_string() == "attempts"));
    assert!(errors.iter().any(|error| {
        error.path().unwrap().to_string() == "password"
            && error.message() == "missing field `password`"
    }));
}

#[test]
fn deserializes_a_valid_urlencoded_form() {
    let credentials =
        eserde::urlencoded::from_str::<Credentials>("username=alice&password=correct&attempts=2")
            .unwrap();

    assert_eq!(
        credentials,
        Credentials {
            username: "alice".to_owned(),
            password: "correct".to_owned(),
            attempts: 2,
        }
    );
}
