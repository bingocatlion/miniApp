//! Round trips for the generated requests and public search results.

use mp_contract::{DevSearch, DistSearch, MethodSpec, TenantSearch};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

/// Verifies that both sides retain the complete public representation.
fn round_trip<T: DeserializeOwned + Serialize>(value: Value) {
    let decoded = serde_json::from_value::<T>(value.clone()).expect("valid search DTO");
    assert_eq!(serde_json::to_value(decoded).unwrap(), value);
}

#[test]
fn preserves_search_queries_and_public_results_by_surface() {
    round_trip::<<DevSearch as MethodSpec>::Req>(
        json!({"q":"天気 + 地図", "type":"versions", "page":2}),
    );
    round_trip::<<TenantSearch as MethodSpec>::Req>(
        json!({"q":"天气", "type":"orgs", "page_size":20}),
    );
    round_trip::<<DistSearch as MethodSpec>::Req>(
        json!({"host":"host-key-id", "q":"天気", "lang":"ja-JP", "limit":2}),
    );
    assert!(serde_json::from_value::<<DevSearch as MethodSpec>::Req>(
        json!({"q":"天气", "type":"orgs"})
    )
    .is_err());

    let app_id = "mp_app_01K4K37TAQFPTC7Z4H18K12EZV";
    let pagination = json!({"page":1, "page_size":20, "total":2, "total_pages":1});
    let highlight = json!([{"text":"天気", "matched":true}, {"text":"予報", "matched":false}]);
    let app = json!({"kind":"app", "app_id":app_id, "name":"天気予報", "highlight":highlight});
    let version = json!({"kind":"version", "app_id":app_id, "version_id":"mp_ver_01K4K37TAQFPTC7Z4H18K12EZV", "version_code":73, "name":"v1.2", "highlight":[]});
    let org = json!({"kind":"org", "org_id":"mp_org_01K4K37TAQFPTC7Z4H18K12EZV", "name":"天気予報社", "highlight":highlight});
    round_trip::<<DevSearch as MethodSpec>::Resp>(
        json!({"items":[app,version], "fallback":false, "pagination":pagination}),
    );
    let mut draft = version.clone();
    draft["version_code"] = Value::Null;
    round_trip::<<DevSearch as MethodSpec>::Resp>(
        json!({"items":[draft], "fallback":true, "pagination":pagination}),
    );
    round_trip::<<TenantSearch as MethodSpec>::Resp>(
        json!({"items":[org,draft], "fallback":true, "pagination":pagination}),
    );
    assert!(serde_json::from_value::<<DevSearch as MethodSpec>::Resp>(
        json!({"items":[org], "fallback":true, "pagination":pagination})
    )
    .is_err());

    round_trip::<<DistSearch as MethodSpec>::Resp>(json!({"items":[{
        "appId":app_id, "name":"天気予報", "category":null, "icon_url":null, "versionCode":73, "highlight":highlight
    }], "next_cursor":null}));
    assert!(
        serde_json::from_value::<<DistSearch as MethodSpec>::Resp>(json!({"items":[]})).is_err()
    );
}

#[cfg(feature = "server")]
mod http {
    use actix_web::{test, App, HttpRequest};
    use mp_contract::server::{mount, Handle, RawJson};
    use mp_contract::{DistSearch, DistSearchRequest, DistSearchResponse, DistSearchResponseItems};
    use serde_json::{json, Value};

    #[derive(Clone)]
    struct EchoDecodedQuery;

    impl Handle<DistSearch> for EchoDecodedQuery {
        type Error = actix_web::error::InternalError<&'static str>;

        /// Returns observable request values through the generated distribution DTO.
        async fn handle(
            &self,
            _req: HttpRequest,
            _path: Vec<String>,
            query: DistSearchRequest,
        ) -> Result<DistSearchResponse, Self::Error> {
            Ok(DistSearchResponse {
                items: vec![DistSearchResponseItems {
                    app_id: "mp_app_01K4K37TAQFPTC7Z4H18K12EZV".into(),
                    category: None,
                    highlight: vec![],
                    icon_url: None,
                    name: query.q,
                    version_code: query.limit.unwrap(),
                }],
                next_cursor: None,
            })
        }
    }

    #[actix_web::test]
    async fn mounted_search_decodes_url_encoding_and_numeric_query_fields() {
        let app = test::init_service(App::new().configure(|cfg| {
            mount::<DistSearch, _, _>(cfg, EchoDecodedQuery, RawJson);
        }))
        .await;
        let request = test::TestRequest::get()
            .uri("/v1/dist/search?host=test-key&q=%E5%A4%A9%E6%B0%97+%2B+map&limit=2")
            .to_request();
        let response = test::call_service(&app, request).await;
        let status = response.status();
        let body = test::read_body(response).await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["items"][0]["name"], "天気 + map");
        assert_eq!(value["items"][0]["versionCode"], json!(2));

        let duplicate = test::TestRequest::get()
            .uri("/v1/dist/search?host=test-key&q=one&q=two&limit=2")
            .to_request();
        assert_eq!(test::call_service(&app, duplicate).await.status(), 400);
    }
}
