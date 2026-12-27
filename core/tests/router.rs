use ltepilot_core::guard::{Action, Policy, Watch};
use ltepilot_core::{Mode, Router, ALL};
use std::sync::atomic::AtomicUsize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
#[test]
fn masks() {
    for m in ["0", "gg", "10", "8000001F", ""] {
        assert!(Mode::new(m).is_err())
    }
    for m in ["45", "44", "8000044", ALL] {
        assert!(Mode::new(m).is_ok())
    }
}
#[tokio::test]
async fn roundtrip() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let fail = Arc::new(AtomicBool::new(false));
    let deny = fail.clone();
    let posts = Arc::new(AtomicUsize::new(0));
    let count = posts.clone();
    let reject = Arc::new(AtomicBool::new(false));
    let bad = reject.clone();
    let server = tokio::spawn(async move {
        let mut mode =
            "<NetworkMode>00</NetworkMode><NetworkBand>FFFF</NetworkBand><LTEBand>45</LTEBand>"
                .to_string();
        let mut retry = true;
        loop {
            let (mut stream, _) = l.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                let s = String::from_utf8_lossy(&bytes);
                if s.contains("\r\n\r\n") && (s.starts_with("GET") || s.ends_with("</request>")) {
                    break;
                }
            }
            let s = String::from_utf8(bytes).unwrap();
            let path = s.split_whitespace().nth(1).unwrap();
            let mut error = "";
            if s.starts_with("POST") {
                assert!(s
                    .to_lowercase()
                    .contains("__requestverificationtoken: token"));
                assert!(s.contains("SessionID=abc"))
            }
            let body = match path {
                "/api/user/state-login" => "<password_type>4</password_type>",
                "/api/webserver/SesTokInfo" => {
                    "<SesInfo>SessionID=abc</SesInfo><TokInfo>token</TokInfo>"
                }
                "/api/user/login" => {
                    if count.fetch_add(1, Ordering::SeqCst) == 0 {
                        error = "125002"
                    }
                    if bad.load(Ordering::SeqCst) {
                        error = "108006"
                    }
                    assert!(s.contains("<Password>NDIwNzAxM2VjNzA3ZDVkNDYyZGU0MTJkZjU5NWM4MmFhZmI2OTk3ODFjMTA0ZTM5N2MzZGNiOWYwYzhmNDE5Nw==</Password>"));
                    "OK"
                }
                "/api/device/signal" => "<band>3</band><rsrp>-89dBm</rsrp>",
                "/api/monitoring/status" => "<CurrentNetworkType>1011</CurrentNetworkType>",
                "/api/net/net-mode" if s.starts_with("POST") => {
                    if retry {
                        retry = false;
                        error = "125001"
                    } else if deny.load(Ordering::SeqCst) {
                        error = "112003"
                    } else {
                        mode = s
                            .split("<request>")
                            .nth(1)
                            .unwrap()
                            .split("</request>")
                            .next()
                            .unwrap()
                            .to_string()
                    };
                    "OK"
                }
                "/api/net/net-mode" => mode.as_str(),
                _ => panic!("{path}"),
            };
            let xml = if error.is_empty() {
                format!("<response>{body}</response>")
            } else {
                format!("<error><code>{error}</code></error>")
            };
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        xml.len(),
                        xml
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let db = std::env::temp_dir().join(format!("pilot-test-{}.db", std::process::id()));
    let router = || Router::new(&url, "admin".into(), "test".into(), db.clone()).unwrap();
    let r = router();
    r.login().await.unwrap();
    let old = r.mode().await.unwrap();
    assert_eq!(old.network_mode, "00");
    assert_eq!(r.sample().await.unwrap()["rsrp"], "-89dBm");
    assert_eq!(r.history().unwrap().len(), 1);
    let cancel = AtomicBool::new(false);
    r.scan(&cancel, 5, |v| {
        if v["phase"] == "start" {
            cancel.store(true, Ordering::SeqCst)
        }
    })
    .await
    .unwrap();
    assert_eq!(r.mode().await.unwrap(), old);
    assert!(r.pending().unwrap().is_none());
    cancel.store(false, Ordering::SeqCst);
    assert!(r
        .scan(&cancel, 5, |v| {
            if v["phase"] == "start" {
                cancel.store(true, Ordering::SeqCst);
                fail.store(true, Ordering::SeqCst)
            }
        })
        .await
        .is_err());
    drop(r);
    fail.store(false, Ordering::SeqCst);
    let r = router();
    r.login().await.unwrap();
    assert_eq!(r.pending().unwrap().unwrap(), old);
    let mut hold = Watch::default();
    let check = Policy {
        target: "45".into(),
        startup: false,
        monitor: true,
        repair: true,
        seconds: 30,
        notify: true,
    };
    assert!(hold.check(&r, &check).await.unwrap_err().contains("掃描"));
    assert!(hold.paused);
    r.recover().await.unwrap();
    assert!(r.pending().unwrap().is_none());
    assert_eq!(r.mode().await.unwrap(), old);
    let mut w = Watch::default();
    let mut p = Policy {
        target: "45".into(),
        startup: true,
        monitor: false,
        repair: false,
        seconds: 30,
        notify: true,
    };
    w.reset(true);
    assert_eq!(w.decide(&p, &old).unwrap(), Action::Apply);
    let (m, _, changed) = w.check(&r, &p).await.unwrap();
    assert!(changed);
    assert_eq!(m, Mode::new("45").unwrap());
    assert!(!w.active(&p));
    p.monitor = true;
    fail.store(true, Ordering::SeqCst);
    assert!(!w.check(&r, &p).await.unwrap().2); // a redundant write would be rejected
    fail.store(false, Ordering::SeqCst);
    r.set(&old).await.unwrap();
    assert_eq!(w.decide(&p, &old).unwrap(), Action::Report);
    assert_eq!(w.check(&r, &p).await.unwrap().0, old);
    assert_eq!(r.mode().await.unwrap(), old);
    p.repair = true;
    assert!(w.check(&r, &p).await.unwrap().2);
    assert_eq!(r.mode().await.unwrap(), Mode::new("45").unwrap());
    r.set(&old).await.unwrap();
    fail.store(true, Ordering::SeqCst);
    for i in 1..=3 {
        assert!(w.check(&r, &p).await.is_err());
        assert_eq!(w.failures, i)
    }
    assert!(w.paused);
    assert_eq!(w.decide(&p, &old).unwrap(), Action::Halt);
    fail.store(false, Ordering::SeqCst);
    reject.store(true, Ordering::SeqCst);
    let fresh = router();
    assert!(fresh.login().await.unwrap_err().contains("108006"));
    assert!(fresh.login().await.unwrap_err().contains("已停止"));
    assert_eq!(posts.load(Ordering::SeqCst), 4);
    server.abort();
    std::fs::remove_file(db).unwrap()
}
