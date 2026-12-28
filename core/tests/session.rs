use ltepilot_core::Router;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{sleep, Duration},
};

#[tokio::test]
async fn expired_session_survives_repeated_token_failure() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let db = std::env::temp_dir().join(format!("pilot-session-{}.db", std::process::id()));
    let r = Router::new(&url, "admin".into(), "test".into(), db.clone()).unwrap();
    let server = tokio::spawn(async move {
        let mut round = 0;
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            loop {
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                assert_ne!(n, 0);
                data.extend_from_slice(&buf[..n]);
                let s = String::from_utf8_lossy(&data);
                if s.contains("\r\n\r\n") && (s.starts_with("GET") || s.ends_with("</request>")) {
                    break;
                }
            }
            let s = String::from_utf8(data).unwrap();
            let path = s.split_whitespace().nth(1).unwrap();
            let mut header = "";
            let expired = "<error><code>125003</code></error>";
            let xml=match path{
 "/api/user/state-login"=>{round+=1;assert!(!s.to_lowercase().contains("cookie:"));"<response><password_type>4</password_type></response>".to_string()},
 "/api/webserver/SesTokInfo"=>format!("<response><SesInfo>SessionID=s{round}</SesInfo><TokInfo>t{round}</TokInfo></response>"),
 "/api/user/login"=>{
 assert!(s.contains(&format!("SessionID=s{round}")));
 assert!(s.to_lowercase().contains(&format!("__requestverificationtoken: t{round}")));
 if round==2||round==3{header="Set-Cookie: stale=yes; Path=/\r\n";expired.into()}else{"<response>OK</response>".into()}
 },
 "/api/device/signal" if round==1=>expired.into(),
 "/api/device/signal"=>{assert_eq!(round,4);"<response><band>28</band></response>".into()},
 "/api/monitoring/status"=>"<response><CurrentNetworkType>19</CurrentNetworkType></response>".into(),
 _=>panic!("{path}")
 };
            stream.write_all(format!("HTTP/1.1 200 OK\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{xml}",xml.len()).as_bytes()).await.unwrap();
            if path == "/api/monitoring/status" {
                break;
            }
        }
    });
    r.login().await.unwrap();
    assert!(r.sample().await.unwrap_err().contains("125003"));
    assert!(!r.rejected() && r.reconnecting());
    assert!(r.mode().await.unwrap_err().contains("等待自動重連"));
    sleep(Duration::from_millis(5100)).await;
    assert_eq!(r.sample().await.unwrap()["band"], "28");
    assert!(!r.reconnecting());
    server.await.unwrap();
    std::fs::remove_file(db).unwrap();
}
