use actix_web::{error::ErrorConflict, http::StatusCode, test, web, App, HttpResponse};
use eserde_actix::{Form, Json, JsonConfig};

#[derive(Debug, eserde::Deserialize)]
#[allow(dead_code)]
struct Credentials {
    username: String,
    password: String,
    attempts: u8,
}

async fn json_handler(_: Json<Credentials>) -> HttpResponse {
    HttpResponse::Ok().finish()
}

async fn form_handler(_: Form<Credentials>) -> HttpResponse {
    HttpResponse::Ok().finish()
}

#[actix_web::test]
async fn json_reports_multiple_field_errors_as_problem_details() {
    let app = test::init_service(App::new().route("/json", web::post().to(json_handler))).await;
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/json")
            .insert_header(("content-type", "application/json"))
            .set_payload(r#"{"username":"alice","attempts":"no"}"#)
            .to_request(),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response.headers().get("content-type").unwrap(),
        "application/problem+json"
    );
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(body["type"], "invalid_request");
    let errors = body["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    assert!(errors
        .iter()
        .any(|error| error["source"]["pointer"] == "/password"));
}

#[actix_web::test]
async fn form_reports_multiple_field_errors_as_problem_details() {
    let app = test::init_service(App::new().route("/form", web::post().to(form_handler))).await;
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/form")
            .insert_header(("content-type", "application/x-www-form-urlencoded"))
            .set_payload("username=alice&attempts=no")
            .to_request(),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(body["type"], "invalid_request");
    let errors = body["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    assert!(errors
        .iter()
        .any(|error| error["source"]["pointer"] == "/password"));
}

#[actix_web::test]
async fn configured_body_limit_is_enforced() {
    let app = test::init_service(
        App::new()
            .app_data(JsonConfig::default().limit(4))
            .route("/json", web::post().to(json_handler)),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/json")
            .insert_header(("content-type", "application/json"))
            .set_payload(r#"{"username":"alice"}"#)
            .to_request(),
    )
    .await;

    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[actix_web::test]
async fn custom_json_rejection_handler_overrides_problem_details() {
    let app = test::init_service(
        App::new()
            .app_data(JsonConfig::default().error_handler(|_, _| ErrorConflict("custom")))
            .route("/json", web::post().to(json_handler)),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/json")
            .insert_header(("content-type", "application/json"))
            .set_payload("not-json")
            .to_request(),
    )
    .await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
}
