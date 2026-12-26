//! The Remote page's pairing sheet and device rows, drawn in a whole UI.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rush_ui_settings::remote::{Device, PairSheet, Pairing, qr_lines, sections};

use super::*;
use crate::frame::sheet::Sheet;

fn sheet(url: &str) -> PairSheet {
    PairSheet {
        p: Pairing {
            code: "ABCD2345".into(),
            url: url.into(),
            expires: String::new(),
            ssh: "ssh -p 2222 rush@mac".into(),
            host_key: "SHA256:xyz".into(),
        },
        err: None,
        opened: 0,
        paired: None,
        gone: Arc::new(AtomicBool::new(false)),
    }
}

/// The link as a QR code where there's room, the link itself where
/// there isn't, and the code under either (pairSheet.body).
#[test]
fn pair_sheet_draws_the_qr_code() {
    let m = crate::new_model("0.1.0");
    let url = "https://rush.example.ts.net:8443/pair#ABCD2345";
    let qr = qr_lines(url);
    assert_eq!(
        qr.len(),
        23,
        "a 41-module code and its quiet zone, two to a row"
    );
    assert!(qr.iter().all(|l| l.width() == 45));
    let tall = sheet(url).body(&m, 66, 60);
    let text: Vec<String> = tall.iter().map(Line::plain).collect();
    assert_eq!(text.iter().filter(|l| l.contains('▀')).count(), 23);
    assert!(
        text.iter()
            .any(|l| l.contains("or from an SSH app:  ssh -p 2222 rush@mac"))
    );
    assert!(
        text.iter()
            .any(|l| l.contains("Code ABCD-2345 · works once"))
    );
    assert!(tall.iter().all(|l| l.width() <= 66));
    let short = sheet(url).body(&m, 66, 20);
    let text: Vec<String> = short.iter().map(Line::plain).collect();
    assert!(!text.iter().any(|l| l.contains('▀')));
    assert!(
        text.iter()
            .any(|l| l.contains("Make the window taller for the QR code"))
    );
    assert!(text.iter().any(|l| l == url));
    let none = sheet("").body(&m, 66, 60);
    let text: Vec<String> = none.iter().map(Line::plain).collect();
    assert!(
        text.iter()
            .any(|l| l.contains("from an SSH app:") && !l.contains("or from"))
    );
}

/// Serve's state and each device's last sighting in Go's colours:
/// running green and the counts dim, a sighting dim (remoteSections,
/// deviceRow).
#[test]
fn serve_and_devices_in_colour() {
    let mut m = crate::new_model("0.1.0");
    {
        let r = &mut m.kept::<State>().remote;
        r.devs = vec![Device {
            id: "d1".into(),
            kind: "web".into(),
            name: "iPhone".into(),
            ..Device::default()
        }];
    }
    let secs = sections(&m);
    let serve = &secs[0].rows[1];
    assert_eq!(serve.value, "running · 1 paired, 0 connected now");
    assert_eq!(serve.styled.spans[0].style.fg, GREEN);
    assert_eq!(serve.styled.spans[1].style.fg, DIM);
    let dev = &secs[1].rows[0];
    assert_eq!(dev.value, "seen never");
    assert_eq!(dev.styled.spans[0].style.fg, DIM);
    let row = form::setting_row(false, dev, 20, 12, 80);
    assert!(
        row.spans
            .iter()
            .any(|s| s.text == "seen never" && s.style.fg == DIM)
    );
}

/// Other machines are always there to add; one that's added says whether
/// it's connected, and x twice takes it away.
#[test]
fn other_machines_have_their_rows() {
    use rush_ui_settings::connect::Machine;
    let mut m = crate::new_model("0.1.0");
    let others = |m: &Model| {
        let all = sections(m);
        let s = all.iter().find(|s| s.title == "Other machines").unwrap();
        s.rows
            .iter()
            .map(|r| (r.label.clone(), r.value.clone()))
            .collect::<Vec<_>>()
    };
    let add = "Connect a machine";
    assert_eq!(others(&m).len(), 1);
    assert_eq!(others(&m)[0].0, add);
    m.kept::<State>().remote.cfg.peers = [("studio", true), ("nas", false)]
        .map(|(n, up)| Machine {
            name: n.into(),
            url: format!("https://{n}.test"),
            up,
        })
        .to_vec();
    let rows = others(&m);
    assert_eq!(rows[0], ("studio".into(), "● connected".into()));
    assert_eq!(rows[1], ("nas".into(), "○ not answering".into()));
    assert_eq!(rows[2].0, add);
    let key = {
        let all = sections(&m);
        let s = all.iter().find(|s| s.title == "Other machines").unwrap();
        s.rows[1].key.clone().unwrap()
    };
    key(&mut m, "x");
    assert_eq!(others(&m)[1].1, "x again to take it away");
}

/// #connect takes the whole link, or an address and then its code; what's
/// missing is asked for, and an address isn't lost to a wrong code.
#[test]
fn connecting_asks_for_what_is_missing() {
    use rush_ui_settings::connect::{self, ConnectSheet};
    let mut m = crate::new_model("0.1.0");
    (m.w, m.h) = (100, 30);
    connect::command(&mut m, "");
    let at = |m: &mut Model| {
        let s = m.sheet_as::<ConnectSheet>().unwrap();
        (
            s.at.clone(),
            s.text.iter().collect::<String>(),
            s.err.clone(),
        )
    };
    let enter = Press::of("enter").unwrap();
    m.sheet_key(&enter);
    assert_eq!(at(&mut m).2, "paste the link first");
    let f: Vec<String> = m.frame().iter().map(Line::plain).collect();
    assert!(f.iter().any(|l| l.contains("Pair a device")), "{f:#?}");
    connect::command(&mut m, "box.test:8443");
    assert_eq!(
        at(&mut m),
        ("https://box.test:8443".into(), String::new(), String::new())
    );
    // Nothing typed yet: it waits for the code, sending nothing.
    m.sheet_key(&enter);
    assert!(!m.sheet_as::<ConnectSheet>().unwrap().busy);
    // One with a provider of yours says so, and only it.
    let shown = |m: &mut Model| {
        let f: Vec<String> = m.frame().iter().map(Line::plain).collect();
        f.join("\n")
    };
    assert!(!shown(&mut m).contains("browser"));
    let s = m.sheet_as::<ConnectSheet>().unwrap();
    s.signs_in = "https://other.test".into();
    assert!(!shown(&mut m).contains("browser"), "another address's");
    let s = m.sheet_as::<ConnectSheet>().unwrap();
    s.signs_in = "https://box.test:8443".into();
    assert!(shown(&mut m).contains("or press enter to sign in in your browser"));
    let s = m.sheet_as::<ConnectSheet>().unwrap();
    s.site = ("login.test".into(), "https://login.test/x".into());
    assert!(shown(&mut m).contains("sign in at login.test in your browser"));
    m.sheet_as::<ConnectSheet>().unwrap().site = Default::default();
    // Backspace goes back to the address.
    m.sheet_key(&Press::of("backspace").unwrap());
    assert_eq!(at(&mut m).1, "https://box.test:8443");
}
