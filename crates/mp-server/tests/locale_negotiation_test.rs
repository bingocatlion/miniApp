//! f2 task 5.4: language negotiation order and `Content-Language` (`api-conventions.md` §7).

use actix_web::{test as atest, web, App, HttpRequest, HttpResponse};
use mp_server::i18n::negotiation::{negotiate_locale, LocaleSources};
use mp_server::i18n::SUPPORTED_LOCALES;
use mp_server::middleware::i18n::{get_locale, I18nMiddleware};
use mp_server::request_context::current_locale;

fn sources(
    query: Option<&str>,
    user: Option<&str>,
    accept: Option<&str>,
    tenant: Option<&str>,
) -> LocaleSources {
    LocaleSources {
        query: query.map(str::to_owned),
        user: user.map(str::to_owned),
        accept_language: accept.map(str::to_owned),
        tenant_default: tenant.map(str::to_owned),
    }
}

#[test]
fn locale_negotiation_test() {
    // (case, ?lang, users.locale, Accept-Language, tenant default, expected)
    let cases = [
        (
            "query wins over header",
            Some("ja-JP"),
            None,
            Some("en-US"),
            None,
            "ja-JP",
        ),
        (
            "user preference before header",
            None,
            Some("ja-JP"),
            Some("en-US"),
            Some("en-US"),
            "ja-JP",
        ),
        (
            "header before tenant default",
            None,
            None,
            Some("en-US,ja;q=0.5"),
            Some("ja-JP"),
            "en-US",
        ),
        (
            "tenant default when header unsupported",
            None,
            None,
            Some("fr-FR"),
            Some("en-US"),
            "en-US",
        ),
        (
            "anonymous unsupported header falls back",
            None,
            None,
            Some("fr-FR"),
            None,
            "zh-CN",
        ),
        (
            "unsupported query is skipped",
            Some("fr-FR"),
            Some("en-US"),
            None,
            None,
            "en-US",
        ),
    ];
    for (name, q, user, accept, tenant, expected) in cases {
        let got = negotiate_locale(&sources(q, user, accept, tenant), SUPPORTED_LOCALES);
        assert_eq!(got, expected, "{name}");
    }
}

async fn echo_locale(req: HttpRequest) -> HttpResponse {
    HttpResponse::Ok().body(format!("{}|{}", get_locale(&req), current_locale()))
}

#[actix_web::test]
async fn middleware_sets_extension_context_and_content_language() {
    let app = atest::init_service(
        App::new()
            .wrap(I18nMiddleware)
            .route("/x", web::get().to(echo_locale)),
    )
    .await;

    let req = atest::TestRequest::get()
        .uri("/x?lang=ja-JP")
        .insert_header(("Accept-Language", "en-US"))
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.headers().get("content-language").unwrap(), "ja-JP");
    let body = atest::read_body(res).await;
    assert_eq!(body, "ja-JP|ja-JP");

    let req = atest::TestRequest::get()
        .uri("/x")
        .insert_header(("Accept-Language", "fr-FR"))
        .to_request();
    let res = atest::call_service(&app, req).await;
    assert_eq!(res.headers().get("content-language").unwrap(), "zh-CN");
}
