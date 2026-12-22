//! Optional, same-origin administration UI. Only a fixed list of static
//! assets is public. Every operation uses the normal authenticated API.
use crate::{Error, Service};
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};

pub fn routes() -> Router<Service> {
    Router::new()
        .route("/admin", get(|| async { Redirect::permanent("/admin/") }))
        .route(
            "/admin/",
            get(|State(service): State<Service>| async move {
                let mut page = asset(
                    "text/html; charset=utf-8",
                    include_str!("../admin/index.html"),
                );
                if let Some(origin) = service.media.as_ref().and_then(|s| s.upload_origin())
                    && let Ok(policy) = HeaderValue::from_str(&CSP.replace(
                        "connect-src 'self'",
                        &format!("connect-src 'self' {origin}"),
                    ))
                {
                    page.headers_mut()
                        .insert(header::CONTENT_SECURITY_POLICY, policy);
                }
                page
            }),
        )
        .route("/admin/{file}", get(file))
}
async fn file(Path(name): Path<String>) -> Result<Response, Error> {
    let js = "text/javascript; charset=utf-8";
    let (mime, data) = match name.as_str() {
        "rble.svg" => (
            "image/svg+xml",
            include_str!("../../clients/assets/rble.svg"),
        ),
        "admin.css" => (
            "text/css; charset=utf-8",
            include_str!("../admin/admin.css"),
        ),
        "app.js" => (js, include_str!("../admin/app.js")),
        "extensions.js" => (js, include_str!("../admin/extensions.js")),
        "releases.js" => (js, include_str!("../admin/releases.js")),
        "config.js" => (js, include_str!("../admin/config.js")),
        "ui.js" => (js, include_str!("../admin/ui.js")),
        "people.js" => (js, include_str!("../admin/people.js")),
        "access.js" => (js, include_str!("../admin/access.js")),
        "rooms.js" => (js, include_str!("../admin/rooms.js")),
        "media.js" => (js, include_str!("../admin/media.js")),
        "bubble.js" => (js, include_str!("../admin/bubble.js")),
        "wardrobe.js" => (js, include_str!("../admin/wardrobe.js")),
        _ => return Err(Error::NOT_FOUND),
    };
    Ok(asset(mime, data))
}
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; object-src 'none'";
fn asset(mime: &'static str, data: &'static str) -> Response {
    let mut response = ([(header::CONTENT_TYPE, mime)], data).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("microphone=(), camera=(), geolocation=()"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}
