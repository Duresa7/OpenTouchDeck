//! Brandfetch with the user's own keys, proven against a local stand-in for Brandfetch. No test
//! reaches the real Brandfetch.
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::IntoResponse,
    routing::get,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use td_companion::{
    api::NoQuery,
    features::{
        assets::{Create, CreateAsset},
        brandfetch::{
            ApiKeyBody, BrandfetchSession, ClientIdBody, ClientIdDelete, ClientIdPut, Get,
            KeyDelete, KeyPut, KeyTest, RefreshReport,
        },
        jobs::List as JobList,
        layouts::{LastSeen, LayoutBody, LayoutPath, Push},
    },
    icon_picker::Source as IconSource,
    jobs::{Job, JobState},
    testing::TestCompanion,
};
use td_core::{Layout, Orientation, app_dirs::Dirs};

const KEY: &str = "test-api-key";
const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#e01020"/></svg>"##;

/// How the stand-in answers `GET /v2/brands/{brand}`.
#[derive(Clone)]
enum Answer {
    Brand(Value),
    Status(u16, Option<&'static str>),
    /// A 302 to this URL.
    Redirect(String),
    /// A 401 whose body and headers repeat the key back.
    Echo,
}
struct Fake {
    answer: Answer,
    per_brand: BTreeMap<String, Answer>,
    svg: Vec<u8>,
    /// Where `/files/moved.*` redirects to.
    moved: String,
    /// Every request as `(path and query, authorization header)`.
    seen: Vec<(String, Option<String>)>,
}
type Shared = Arc<Mutex<Fake>>;

fn png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(20, 10, image::Rgba([16, 160, 32, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
fn redirect(to: &str) -> axum::response::Response {
    (StatusCode::FOUND, [("location", to.to_owned())]).into_response()
}
fn seen(uri: &Uri, headers: &HeaderMap) -> (String, Option<String>) {
    let auth = headers
        .get("authorization")
        .map(|v| v.to_str().unwrap().to_owned());
    (uri.path_and_query().unwrap().as_str().to_owned(), auth)
}
async fn brand(
    State(fake): State<Shared>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> axum::response::Response {
    let mut fake = fake.lock();
    fake.seen.push(seen(&uri, &headers));
    let answer = fake
        .per_brand
        .get(&id)
        .cloned()
        .unwrap_or_else(|| fake.answer.clone());
    match answer {
        Answer::Brand(body) => axum::Json(body).into_response(),
        Answer::Redirect(to) => redirect(&to),
        Answer::Echo => {
            let auth = headers["authorization"].to_str().unwrap().to_owned();
            (
                StatusCode::UNAUTHORIZED,
                [
                    ("x-bf-error", auth.clone()),
                    ("www-authenticate", auth.clone()),
                ],
                format!("{{\"message\":\"Invalid key {auth}\"}}"),
            )
                .into_response()
        }
        Answer::Status(status, reason) => {
            let mut response = StatusCode::from_u16(status).unwrap().into_response();
            if let Some(reason) = reason {
                response
                    .headers_mut()
                    .insert("x-bf-error", reason.parse().unwrap());
            }
            response
        }
    }
}
async fn file(
    State(fake): State<Shared>,
    Path(name): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> axum::response::Response {
    let mut fake = fake.lock();
    fake.seen.push(seen(&uri, &headers));
    if name.starts_with("moved") {
        return redirect(&fake.moved);
    }
    if name.ends_with(".png") {
        ([("content-type", "image/png")], png()).into_response()
    } else {
        ([("content-type", "image/svg+xml")], fake.svg.clone()).into_response()
    }
}
async fn search(State(fake): State<Shared>, Path(q): Path<String>) -> axum::Json<Value> {
    fake.lock().seen.push((format!("/v2/search/{q}"), None));
    axum::Json(json!([{"name": "Example", "domain": "example.com", "brandId": "example.com"}]))
}

/// A local stand-in for Brandfetch, and its base URL.
async fn stand_in() -> (Shared, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fake = Arc::new(Mutex::new(Fake {
        answer: Answer::Status(500, None),
        per_brand: BTreeMap::new(),
        svg: SVG.into(),
        moved: String::new(),
        seen: vec![],
    }));
    let app = Router::new()
        .route("/v2/brands/{id}", get(brand))
        .route("/v2/search/{q}", get(search))
        .route("/files/{name}", get(file))
        .with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fake, base)
}
/// A Companion whose Brand API calls go to a local stand-in.
async fn rig() -> (TestCompanion, Shared, String) {
    let (fake, base) = stand_in().await;
    let td = TestCompanion::start().await;
    td.brandfetch().use_api(&base);
    (td, fake, base)
}
fn logos(base: &str, kind: &str, formats: &[&str]) -> Value {
    json!({"name": "Example", "domain": "example.com", "logos": [{
        "type": kind, "theme": null,
        "formats": formats.iter().map(|f| json!({"src": format!("{base}/files/{kind}.{f}"), "format": f})).collect::<Vec<_>>(),
    }]})
}
fn pick(brand: &str, logo_type: &str) -> CreateAsset {
    serde_json::from_value(json!({"source": {
        "kind": "brandfetch", "brand": brand, "logo_type": logo_type, "theme": "auto",
        "padding": 4, "background": null, "tint": null,
    }}))
    .unwrap()
}
async fn render(td: &TestCompanion, asset: CreateAsset) -> Job {
    let job = td.call::<Create>((), NoQuery, asset).await.unwrap();
    td.wait(&job).await
}
async fn set_key(td: &TestCompanion) {
    td.call::<KeyPut>((), NoQuery, ApiKeyBody { value: KEY.into() })
        .await
        .unwrap();
}

#[tokio::test]
async fn settings_store_the_client_id_and_keep_the_key_write_only() {
    let td = TestCompanion::start().await;
    let status = td.call::<Get>((), NoQuery, ()).await.unwrap();
    assert_eq!(status.client_id, None);
    assert!(!status.key_set);

    let status = td
        .call::<ClientIdPut>(
            (),
            NoQuery,
            ClientIdBody {
                client_id: " test-client-id ".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(status.client_id.as_deref(), Some("test-client-id"));
    let status = td
        .call::<KeyPut>((), NoQuery, ApiKeyBody { value: KEY.into() })
        .await
        .unwrap();
    assert!(status.key_set);
    // No route ever sends the key back.
    let text = td
        .request::<Get>((), NoQuery, &())
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!text.contains(KEY), "{text}");
    assert!(text.contains("\"key_set\":true"), "{text}");

    for (body, field) in [
        ("", "client_id"),
        ("has space", "client_id"),
        ("a/b", "client_id"),
    ] {
        let response = td
            .request::<ClientIdPut>(
                (),
                NoQuery,
                &ClientIdBody {
                    client_id: body.into(),
                },
            )
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400, "{body}");
        let error: Value = response.json().await.unwrap();
        assert_eq!(error["error"]["code"], "request.invalid");
        assert_eq!(error["error"]["details"]["part"], field);
    }
    let response = td
        .request::<KeyPut>((), NoQuery, &ApiKeyBody { value: " ".into() })
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);

    let status = td.call::<KeyDelete>((), NoQuery, ()).await.unwrap();
    assert!(!status.key_set);
    let status = td.call::<ClientIdDelete>((), NoQuery, ()).await.unwrap();
    assert_eq!(status.client_id, None);
}

fn csp_of(response: &reqwest::Response) -> String {
    response.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn the_csp_opens_to_brandfetch_only_while_a_client_id_is_set() {
    let td = TestCompanion::start().await;
    let port = td.url.rsplit(':').next().unwrap().to_owned();
    let closed = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' blob: data:; connect-src 'self' ws://127.0.0.1:{port}; \
         font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    );
    let index = || td.raw().get("/");
    let before = csp_of(&index().send().await.unwrap());
    assert_eq!(before, closed);
    // An API key alone opens nothing: search needs the client ID.
    set_key(&td).await;
    assert_eq!(csp_of(&index().send().await.unwrap()), closed);

    td.call::<ClientIdPut>(
        (),
        NoQuery,
        ClientIdBody {
            client_id: "test-client-id".into(),
        },
    )
    .await
    .unwrap();
    let open = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' blob: data: https://cdn.brandfetch.io https://asset.brandfetch.io; \
         connect-src 'self' ws://127.0.0.1:{port} https://api.brandfetch.io; \
         font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    );
    assert_eq!(csp_of(&index().send().await.unwrap()), open);
    let api = td.request::<Get>((), NoQuery, &()).send().await.unwrap();
    assert_eq!(csp_of(&api), open);
    // The document still sends no Referer; the picker's images ask for one themselves.
    assert_eq!(api.headers()["referrer-policy"], "no-referrer");

    td.call::<ClientIdDelete>((), NoQuery, ()).await.unwrap();
    assert_eq!(csp_of(&index().send().await.unwrap()), closed);
}

#[tokio::test]
async fn a_pick_renders_svg_and_png_logos_with_the_key_and_never_searches() {
    let (td, fake, base) = rig().await;
    set_key(&td).await;

    fake.lock().answer = Answer::Brand(logos(&base, "icon", &["png", "svg", "jpeg"]));
    let done = render(&td, pick("example.com", "icon")).await;
    assert_eq!(done.state, JobState::Succeeded, "{done:?}");
    let result = done.result.unwrap();
    assert_eq!(
        (result["width"].clone(), result["kind"].clone()),
        (json!(64), json!("tdi1"))
    );

    fake.lock().answer = Answer::Brand(logos(&base, "symbol", &["jpeg", "png"]));
    let done = render(&td, pick("id_example01", "symbol")).await;
    assert_eq!(done.state, JobState::Succeeded, "{done:?}");
    assert_ne!(done.result.unwrap()["id"], result["id"]);

    let seen = fake.lock().seen.clone();
    let bearer = Some(format!("Bearer {KEY}"));
    assert_eq!(
        seen,
        [
            ("/v2/brands/example.com".to_owned(), bearer.clone()),
            ("/files/icon.svg".to_owned(), None),
            ("/v2/brands/id_example01".to_owned(), bearer),
            ("/files/symbol.png".to_owned(), None),
        ],
        "SVG first, then PNG; the key goes only to the Brand API; no search"
    );
    let status = td.call::<Get>((), NoQuery, ()).await.unwrap();
    assert_eq!(status.logos, 2);
}

#[tokio::test]
async fn every_brand_api_failure_maps_to_a_clear_job_error() {
    let (td, fake, base) = rig().await;
    fake.lock().answer = Answer::Brand(logos(&base, "icon", &["svg"]));
    let done = render(&td, pick("example.com", "icon")).await;
    assert_eq!(done.state, JobState::Failed);
    let error = done.error.unwrap();
    assert_eq!(error.code, "brandfetch.no_key");
    assert_eq!(
        error.message,
        "Add your Brandfetch API key in Settings, then retry."
    );
    assert!(fake.lock().seen.is_empty(), "no call without a key");

    set_key(&td).await;
    for (answer, code) in [
        (
            Answer::Status(401, Some("authorization_required")),
            "brandfetch.key_refused",
        ),
        (
            Answer::Status(403, Some("api_key_invalid")),
            "brandfetch.key_refused",
        ),
        (
            Answer::Status(403, Some("no_api_credits")),
            "brandfetch.quota",
        ),
        (
            Answer::Status(429, Some("quota_exceeded")),
            "brandfetch.quota",
        ),
        (
            Answer::Status(404, Some("brand_not_found")),
            "brandfetch.not_found",
        ),
        (
            Answer::Status(500, Some("internal_error")),
            "brandfetch.unavailable",
        ),
        (
            Answer::Brand(json!({"name": "Example", "logos": []})),
            "brandfetch.no_logo",
        ),
        (
            Answer::Brand(logos("https://cdn.brandfetch.io", "icon", &["svg"])),
            "brandfetch.no_logo",
        ),
    ] {
        fake.lock().answer = answer;
        let done = render(&td, pick("example.com", "icon")).await;
        assert_eq!(done.state, JobState::Failed);
        assert_eq!(done.error.unwrap().code, code);
    }
    let done = render(&td, pick("../etc", "icon")).await;
    assert_eq!(done.error.unwrap().code, "brandfetch.not_found");

    // A brand with no icon gives its symbol, or failing that its logo.
    for kind in ["symbol", "logo"] {
        fake.lock().answer = Answer::Brand(logos(&base, kind, &["png"]));
        let done = render(&td, pick("example.com", "icon")).await;
        assert_eq!(done.state, JobState::Succeeded, "{kind}");
        assert!(
            fake.lock()
                .seen
                .iter()
                .any(|(path, _)| *path == format!("/files/{kind}.png")),
            "{kind}"
        );
    }
}

#[tokio::test]
async fn manual_refresh_gets_each_logo_once_and_replaces_file_icons_in_the_draft() {
    let (td, fake, base) = rig().await;
    set_key(&td).await;
    let device = td.plug_device("mock0001").await;
    let session = BrandfetchSession::new(
        td.handle(),
        Dirs {
            config: td.data_dir().join("config"),
        },
    );
    session
        .save_client_id("fixture-client".into())
        .await
        .unwrap();
    session.set_enabled(true).await.unwrap();
    fake.lock().answer = Answer::Brand(logos(&base, "icon", &["svg"]));
    let picker = td.handle().icon_picker();
    picker.open(IconSource::Brandfetch).await;
    picker.search("example".into(), true).await;
    let picked = picker.pick("brand:example.com").await.unwrap();
    let old_icon = picked.strip_prefix("file:").unwrap();
    let old = td_link::asset::asset_id(&picker.icon_file(&picked).unwrap());
    let assets = td.data_dir().join("assets");
    let mut both = logos(&base, "icon", &["svg"]);
    both["logos"]
        .as_array_mut()
        .unwrap()
        .push(logos(&base, "symbol", &["png"])["logos"][0].clone());
    fake.lock().answer = Answer::Brand(both);
    let other_done = render(&td, pick("brand.example", "symbol")).await;
    assert_eq!(other_done.state, JobState::Succeeded);
    let other = other_done.result.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    fake.lock().svg = SVG.replace("#e01020", "#10a040").into_bytes();
    let gone_done = render(&td, pick("gone.example", "icon")).await;
    assert_eq!(gone_done.state, JobState::Succeeded);
    let gone = gone_done.result.unwrap()["id"].as_str().unwrap().to_owned();
    let layout: Layout = serde_json::from_value(json!({
        "schema": 2, "name": "Logos", "orientation": "landscape",
        "pages": [{"id": "main", "title": "Main", "kind": "grid", "rows": 1, "cols": 3, "tiles": [
            {
                "id": "t0", "label": "Example", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1,
                "icon": picked, "action": {"type": "none"}
            },
            {
                "id": "t1", "label": "Brand", "row": 0, "col": 1, "rowSpan": 1, "colSpan": 1,
                "icon": null, "asset": format!("sha256:{other}"), "action": {"type": "none"}
            },
            {
                "id": "t2", "label": "Gone", "row": 0, "col": 2, "rowSpan": 1, "colSpan": 1,
                "icon": null, "asset": format!("sha256:{gone}"), "action": {"type": "none"}
            }
        ]}]
    }))
    .unwrap();
    let path = || LayoutPath {
        device: device.to_string(),
        orientation: Orientation::Landscape,
    };
    let job = td
        .call::<Push>(path(), NoQuery, LayoutBody::new(&layout))
        .await
        .unwrap();
    assert_eq!(td.wait(&job).await.state, JobState::Succeeded);
    let deck = td.deck(&device);
    let sent = deck.received().len();
    let mut editor = td.handle().open_editor(device.as_str()).unwrap();
    editor.start(layout).unwrap();

    fake.lock().svg = SVG.replace("#e01020", "#2040f0").into_bytes();
    fake.lock().per_brand.insert(
        "gone.example".into(),
        Answer::Status(404, Some("brand_not_found")),
    );
    fake.lock().seen.clear();
    session.refresh_logos().await.unwrap();
    assert_eq!(
        session.view().refresh_report,
        Some(RefreshReport {
            refreshed: 2,
            changed: 1
        })
    );
    let mut requests: Vec<_> = fake
        .lock()
        .seen
        .iter()
        .filter(|(path, _)| path.starts_with("/v2/brands/"))
        .cloned()
        .collect();
    requests.sort();
    assert_eq!(
        requests,
        [
            "/v2/brands/brand.example",
            "/v2/brands/example.com",
            "/v2/brands/gone.example"
        ]
        .map(|path| (path.to_owned(), Some(format!("Bearer {KEY}"))))
    );
    let status = td.call::<Get>((), NoQuery, ()).await.unwrap();
    let new = &status.replaced[&old];
    assert_ne!(new, &old);
    let file = std::fs::read(assets.join(format!("{new}.bin"))).unwrap();
    let new_icon = td_host::icon_pack::icon_id(&file);
    assert_eq!(
        std::fs::read(assets.join(format!("{new_icon}.bin"))).unwrap(),
        file
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if matches!(
                editor.changed().await.unwrap(),
                td_companion::companion::Change::AssetsReplaced
            ) {
                break;
            }
        }
    })
    .await
    .unwrap();
    let draft = serde_json::to_value(editor.draft().unwrap().layout()).unwrap();
    assert_eq!(
        draft["pages"][0]["tiles"][0]["icon"],
        format!("file:{new_icon}")
    );

    // The UI learns the replacement and swaps it in its drafts; the Companion's copy of what
    // the Device shows stays as the Device shows it.
    let copy = td.call::<LastSeen>(path(), NoQuery, ()).await.unwrap();
    let tile = serde_json::to_value(&copy.layout).unwrap()["pages"][0]["tiles"][0].clone();
    assert_eq!(tile["icon"], format!("file:{old_icon}"));
    // The heartbeat, the Live router's Layout checks and the clock keep talking to the Device in
    // the background, and some of that can land after the Job reads `Succeeded`. The replacement
    // reaching the Device would take a Layout or an Asset write.
    let pushed: Vec<_> = td.deck(&device).received()[sent..]
        .iter()
        .filter(|frame| {
            let m = frame["m"].as_str().unwrap_or_default();
            m == "layout.put"
                || m.starts_with("icon.") && m != "icon.list"
                || m.starts_with("v2.asset.") && !matches!(m, "v2.asset.list" | "v2.asset.stat")
        })
        .cloned()
        .collect();
    assert!(pushed.is_empty(), "nothing went to the Device: {pushed:?}");
    assert!(
        !deck.icons().contains(&new_icon),
        "the replacement stays off the Device"
    );
    assert!(deck.icons().contains(old_icon), "the Device keeps its icon");
}

#[tokio::test]
async fn the_key_stays_out_of_urls_redirects_answers_and_errors() {
    let (td, fake, base) = rig().await;
    // A second host stands for anywhere a redirect could lead.
    let (elsewhere, other) = stand_in().await;
    set_key(&td).await;
    let mut errors = vec![];

    // The Brand API redirects: the Companion doesn't follow, so the key goes nowhere else.
    fake.lock().answer = Answer::Redirect(format!("{other}/v2/brands/example.com"));
    let done = render(&td, pick("example.com", "icon")).await;
    let error = done.error.unwrap();
    assert_eq!(error.code, "brandfetch.unavailable");
    errors.push(error);
    // A logo file redirects: never followed either.
    let mut brand = logos(&base, "icon", &["svg"]);
    brand["logos"][0]["formats"][0]["src"] = json!(format!("{base}/files/moved.svg"));
    fake.lock().answer = Answer::Brand(brand);
    fake.lock().moved = format!("{other}/files/icon.svg");
    let done = render(&td, pick("example.com", "icon")).await;
    let error = done.error.unwrap();
    assert_eq!(error.code, "brandfetch.unavailable");
    errors.push(error);
    assert!(
        elsewhere.lock().seen.is_empty(),
        "nothing reached the other host"
    );

    // Brandfetch repeats the key in its answer: none of it reaches an error.
    fake.lock().answer = Answer::Echo;
    let done = render(&td, pick("example.com", "icon")).await;
    let error = done.error.unwrap();
    assert_eq!(error.code, "brandfetch.key_refused");
    errors.push(error);
    let response = td
        .request::<KeyTest>((), NoQuery, &())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 502);
    let text = response.text().await.unwrap();
    assert!(text.contains("brandfetch.key_refused"), "{text}");
    assert!(!text.contains(KEY), "{text}");

    for error in &errors {
        let text = serde_json::to_string(error).unwrap();
        assert!(!text.contains(KEY), "{text}");
    }
    // No route answers with the key: settings, every Job, and a key test.
    for text in [
        td.request::<Get>((), NoQuery, &())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        td.request::<JobList>((), NoQuery, &())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        td.request::<KeyPut>((), NoQuery, &ApiKeyBody { value: KEY.into() })
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
    ] {
        assert!(!text.contains(KEY), "{text}");
    }
    // The key went only as a Bearer header, never in a URL.
    let seen = fake.lock().seen.clone();
    assert!(!seen.is_empty());
    for (url, auth) in &seen {
        assert!(!url.contains(KEY), "{url}");
        if url.starts_with("/v2/brands/") {
            assert_eq!(auth.as_deref(), Some(format!("Bearer {KEY}").as_str()));
        } else {
            assert_eq!(auth, &None, "{url}");
        }
    }
}

#[tokio::test]
async fn saving_the_key_never_calls_brandfetch_and_a_key_test_makes_one_free_call() {
    let (td, fake, _) = rig().await;
    let response = td
        .request::<KeyTest>((), NoQuery, &())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409, "no key yet");
    set_key(&td).await;
    td.call::<ClientIdPut>(
        (),
        NoQuery,
        ClientIdBody {
            client_id: "test-client-id".into(),
        },
    )
    .await
    .unwrap();
    assert!(fake.lock().seen.is_empty(), "saving calls nothing");

    fake.lock().answer = Answer::Brand(json!({"name": "Brandfetch", "logos": []}));
    let status = td.call::<KeyTest>((), NoQuery, ()).await.unwrap();
    assert!(status.key_set);
    assert_eq!(
        fake.lock().seen,
        [(
            "/v2/brands/brandfetch.com".to_owned(),
            Some(format!("Bearer {KEY}"))
        )],
        "one Brand API call, for Brandfetch's own brand"
    );
    fake.lock().answer = Answer::Status(401, None);
    let response = td
        .request::<KeyTest>((), NoQuery, &())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 502);
}

#[tokio::test]
async fn a_hostile_svg_fails_cleanly_and_reads_nothing_outside_the_file() {
    use base64::Engine;
    use std::io::Write;
    let (td, fake, base) = rig().await;
    set_key(&td).await;
    fake.lock().answer = Answer::Brand(logos(&base, "icon", &["svg"]));
    // A local file the hostile SVG links to. Had it been read, the pick would draw its red.
    let local = td.data_dir().join("local.svg");
    std::fs::write(&local, SVG).unwrap();
    let href = url::Url::from_file_path(&local).unwrap();
    let image = |href: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image href="{href}" xlink:href="{href}" width="10" height="10"/></svg>"#
        )
        .into_bytes()
    };
    let nested = format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(SVG)
    );
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(SVG.as_bytes()).unwrap();
    let entity = r##"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY red "#e01020">]><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="&red;"/></svg>"##;
    for (name, svg) in [
        ("an ENTITY", entity.as_bytes().to_vec()),
        ("gzip", gzip.finish().unwrap()),
        ("a local file image", image(href.as_str())),
        ("a nested SVG data: image", image(&nested)),
    ] {
        fake.lock().svg = svg;
        let done = render(&td, pick("example.com", "icon")).await;
        assert_eq!(done.state, JobState::Failed, "{name}");
        let error = done.error.unwrap();
        assert_eq!(
            error.code, "asset.render_failed",
            "{name}: {}",
            error.message
        );
    }
    // The same stand-in still serves a plain SVG that works.
    fake.lock().svg = SVG.into();
    assert_eq!(
        render(&td, pick("example.com", "icon")).await.state,
        JobState::Succeeded
    );
}
