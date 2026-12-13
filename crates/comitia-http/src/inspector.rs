//! Share the inspector and bundled, licensed fonts with the browser test suite.
//! Only known static assets enter the binary. No runtime file lookup.
use axum::{
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub(crate) struct Asset {
    mime: &'static str,
    bytes: &'static [u8],
}

macro_rules! assets {
    ($name:expr, $($mime:expr => [$($file:literal),+]),+ $(,)?) => {
        match $name {
            $($($file => Some(Asset {
                mime: $mime,
                bytes: include_bytes!(concat!("../../../pkg/httpapi/ui/", $file)),
            }),)+)+
            _ => None,
        }
    };
}

pub(crate) fn asset(path: &str) -> Option<Asset> {
    let name = match path {
        "/" | "/ui/" => "index.html",
        _ => path
            .strip_prefix("/ui/")
            .or_else(|| path.strip_prefix('/'))?,
    };
    assets!(name,
        "text/html; charset=utf-8" => ["index.html"],
        "text/javascript; charset=utf-8" => [
            "app.js", "live.mjs", "login.mjs", "actions.mjs", "agents.mjs", "dom.mjs", "model.mjs", "graph.mjs",
            "sequence.mjs", "tree.mjs", "presence.mjs", "wire.mjs", "task-outcomes.mjs"
        ],
        "text/css; charset=utf-8" => ["style.css"],
        "font/woff2" => [
            "IBMPlexSans-Regular-Latin1.woff2","IBMPlexSans-SemiBold-Latin1.woff2",
            "IBMPlexMono-Regular-Latin1.woff2","IBMPlexMono-SemiBold-Latin1.woff2"
        ],
        "text/plain; charset=utf-8" => ["OFL.txt"],
    )
}

impl Asset {
    pub(crate) fn respond(self, method: &Method) -> Response {
        if !matches!(*method, Method::GET | Method::HEAD) {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "GET, HEAD")],
            )
                .into_response();
        }
        let bytes: &[u8] = if *method == Method::HEAD {
            &[]
        } else {
            self.bytes
        };
        (
            [
                (header::CONTENT_TYPE, self.mime),
                (header::CONTENT_SECURITY_POLICY, CSP),
                (header::X_FRAME_OPTIONS, "DENY"),
                (
                    header::HeaderName::from_static("cross-origin-resource-policy"),
                    "same-origin",
                ),
            ],
            bytes,
        )
            .into_response()
    }
}
