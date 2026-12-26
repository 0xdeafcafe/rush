//! The web app: the files in web/ (Go's internal/remote/web), built into the
//! binary as Go embeds them, and served as Go's http.FileServerFS serves
//! an embedded folder (server.go :31, :95).

use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use crate::http::{Request, Response};

/// Each file, its name and what it holds.
const FILES: [(&str, &[u8]); 10] = [
    ("index.html", include_bytes!("../web/index.html")),
    ("app.css", include_bytes!("../web/app.css")),
    ("core.js", include_bytes!("../web/core.js")),
    ("lists.js", include_bytes!("../web/lists.js")),
    ("session.js", include_bytes!("../web/session.js")),
    ("term.js", include_bytes!("../web/term.js")),
    ("app.js", include_bytes!("../web/app.js")),
    ("icon.svg", include_bytes!("../web/icon.svg")),
    (
        "manifest.webmanifest",
        include_bytes!("../web/manifest.webmanifest"),
    ),
    ("sw.js", include_bytes!("../web/sw.js")),
];

/// Names this build's web app, by what its files hold.
pub fn app_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let mut h = Sha256::new();
        for (name, b) in FILES {
            h.update(name);
            h.update((b.len() as u64).to_be_bytes());
            h.update(b);
        }
        h.finalize()[..6]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    })
}

/// What a list stream starts with: {"app":ID}.
pub(crate) fn app_line() -> Vec<u8> {
    format!("{{\"app\":\"{}\"}}", app_id()).into_bytes()
}

/// index.html, saying which app it's of.
fn index() -> Vec<u8> {
    let s = String::from_utf8_lossy(FILES[0].1);
    let id = app_id();
    let mut s = s.replacen("data-app=dev", &format!("data-app={id}"), 1);
    // Each named for this build, a browser can keep them.
    for (name, _) in FILES {
        if name.ends_with(".js") || name.ends_with(".css") {
            s = s.replace(&format!("=/{name}>"), &format!("=/{name}?v={id}>"));
        }
    }
    s.into_bytes()
}

/// A file's type, as Go's mime package names it.
fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |(_, e)| e) {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "svg" => "image/svg+xml",
        // Go's mime has no type for it, and sniffs it as text.
        _ => "text/plain; charset=utf-8",
    }
}

/// The file r asks for.
pub fn serve(r: &Request) -> Response {
    if r.method != "GET" && r.method != "HEAD" {
        let mut x = Response::new(405, "Method Not Allowed\n");
        x.set("Content-Type", "text/plain; charset=utf-8");
        return x;
    }
    // FileServer sends /index.html to its folder.
    if r.path == "/index.html" {
        let mut x = Response::new(301, Vec::new());
        x.set("Location", "./");
        return x;
    }
    let name = match r.path.trim_start_matches('/') {
        "" => "index.html",
        n => n,
    };
    match FILES.iter().find(|(n, _)| *n == name) {
        Some((n, b)) => {
            let b = if *n == "index.html" {
                index()
            } else {
                b.to_vec()
            };
            let mut x = Response::new(200, b);
            x.set("Content-Type", content_type(n));
            x.set("Accept-Ranges", "bytes");
            if r.query_get("v").as_deref() == Some(app_id()) {
                x.set("Cache-Control", "private, max-age=31536000, immutable");
            }
            x
        }
        None => {
            let mut x = Response::new(404, "404 page not found\n");
            x.set("Content-Type", "text/plain; charset=utf-8");
            x.set("X-Content-Type-Options", "nosniff");
            x
        }
    }
}
