//! The server itself: who it is, whether it answers, and the empty answers
//! some apps need before they add a server.

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use http::request::Parts;
use http::{header, Method};
use moss_platform::http::LocalAddr;
use moss_platform::languagecode;
use serde::Serialize;

use crate::auth::Caller;
use crate::context::Context;
use crate::routes::Routes;
use crate::{PRODUCT_NAME, VERSION};

/// The routes of this area.
pub(crate) fn routes(routes: Routes) -> Routes {
    routes
        .route(&[Method::GET, Method::HEAD], "/", root)
        .route(&[Method::GET], "/System/Info/Public", public_info)
        .route(&[Method::GET], "/System/Info", info)
        .route(
            &[Method::GET, Method::POST, Method::HEAD],
            "/System/Ping",
            ping,
        )
        .route(&[Method::GET], "/Branding/Configuration", branding)
        .route(&[Method::GET], "/Branding/Css", css)
        .route(&[Method::GET], "/Branding/Css.css", css)
        .route(&[Method::GET], "/Plugins", empty_list)
        .route(&[Method::GET], "/Packages", empty_list)
        .route(&[Method::GET], "/Localization/Cultures", cultures)
}

/// The root: a line that says what answers here.
async fn root() -> &'static str {
    "kownip: this port is for Jellyfin apps.\n"
}

/// Jellyfin's `PublicSystemInfo`.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct PublicInfo {
    local_address: String,
    server_name: String,
    version: &'static str,
    product_name: &'static str,
    operating_system: &'static str,
    id: String,
    startup_wizard_completed: bool,
}

impl PublicInfo {
    fn of(context: &Context, parts: &Parts) -> PublicInfo {
        PublicInfo {
            local_address: local_address(context, parts),
            server_name: context.server.name(),
            version: VERSION,
            product_name: PRODUCT_NAME,
            // Jellyfin no longer sets it.
            operating_system: "",
            id: context.server.id.clone(),
            startup_wizard_completed: true,
        }
    }
}

/// The address apps use for this listener: the public URL's host on the port
/// the request came to, or the host the request named.
fn local_address(context: &Context, parts: &Parts) -> String {
    let port = parts.extensions.get::<LocalAddr>().map(|a| a.0.port());
    if let (Some(url), Some(port)) = (context.server.public_url(), port) {
        return format!("http://{}:{port}", url.host());
    }
    parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .filter(|h| !h.is_empty())
        .map(|host| format!("http://{host}"))
        .unwrap_or_default()
}

/// `GET /System/Info/Public`. Plezy refuses a server without a text `Id` and
/// `ServerName`.
async fn public_info(State(context): State<Context>, parts: Parts) -> Json<PublicInfo> {
    Json(PublicInfo::of(&context, &parts))
}

/// Jellyfin's `SystemInfo`, the fields the apps read. It names no folder of
/// the server.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Info {
    #[serde(flatten)]
    public: PublicInfo,
    operating_system_display_name: &'static str,
    package_name: &'static str,
    has_pending_restart: bool,
    is_shutting_down: bool,
    supports_library_monitor: bool,
    web_socket_port_number: u16,
    completed_installations: Vec<serde_json::Value>,
    can_self_restart: bool,
    can_launch_web_browser: bool,
    program_data_path: &'static str,
    web_path: &'static str,
    items_by_name_path: &'static str,
    cache_path: &'static str,
    log_path: &'static str,
    internal_metadata_path: &'static str,
    transcoding_temp_path: &'static str,
    cast_receiver_applications: Vec<serde_json::Value>,
    has_update_available: bool,
    encoder_location: &'static str,
    system_architecture: &'static str,
}

/// `GET /System/Info`, for a signed-in user.
async fn info(State(context): State<Context>, _: Caller, parts: Parts) -> Json<Info> {
    let port = parts
        .extensions
        .get::<LocalAddr>()
        .map_or(0, |a| a.0.port());
    Json(Info {
        public: PublicInfo::of(&context, &parts),
        operating_system_display_name: "",
        package_name: "",
        has_pending_restart: false,
        is_shutting_down: false,
        supports_library_monitor: true,
        web_socket_port_number: port,
        completed_installations: Vec::new(),
        can_self_restart: false,
        can_launch_web_browser: false,
        program_data_path: "",
        web_path: "",
        items_by_name_path: "",
        cache_path: "",
        log_path: "",
        internal_metadata_path: "",
        transcoding_temp_path: "",
        cast_receiver_applications: Vec::new(),
        has_update_available: false,
        encoder_location: "System",
        system_architecture: architecture(),
    })
}

/// The processor architecture as Jellyfin names it.
fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "X64",
        "aarch64" => "Arm64",
        "x86" => "X86",
        "arm" => "Arm",
        _ => "X64",
    }
}

/// `/System/Ping`: the product name as a JSON text.
async fn ping() -> Json<&'static str> {
    Json(PRODUCT_NAME)
}

/// Jellyfin's `BrandingOptionsDto`.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Branding {
    login_disclaimer: &'static str,
    splashscreen_enabled: bool,
}

/// `GET /Branding/Configuration`.
async fn branding() -> Json<Branding> {
    Json(Branding {
        login_disclaimer: "kownip works with Jellyfin apps. kownip is not Jellyfin.",
        splashscreen_enabled: false,
    })
}

/// `GET /Branding/Css`: no style sheet.
async fn css() -> Response {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], "").into_response()
}

/// `[]`, for the lists kownip does not have (plugins, packages). Infuse cannot
/// add a server that answers them with an error.
async fn empty_list() -> Json<[(); 0]> {
    Json([])
}

/// Jellyfin's `CultureDto`.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Culture {
    name: &'static str,
    display_name: &'static str,
    #[serde(rename = "TwoLetterISOLanguageName")]
    two_letter: &'static str,
    #[serde(rename = "ThreeLetterISOLanguageName")]
    three_letter: &'static str,
    #[serde(rename = "ThreeLetterISOLanguageNames")]
    three_letters: Vec<&'static str>,
}

/// `GET /Localization/Cultures`: the languages moss names, for the apps'
/// language choices.
async fn cultures() -> Json<Vec<Culture>> {
    Json(
        languagecode::NAMED
            .iter()
            .map(|(two, three, name)| {
                let mut threes = languagecode::three_letter_codes(two);
                if !threes.contains(three) {
                    threes.insert(0, three);
                }
                Culture {
                    name,
                    display_name: name,
                    two_letter: two,
                    three_letter: three,
                    three_letters: threes,
                }
            })
            .collect(),
    )
}
