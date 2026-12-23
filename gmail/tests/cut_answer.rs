//! A send whose answer is cut short, though Gmail has the message.

use mailrs_gmail::{GmailClient, OAuthClient};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn a_send_whose_answer_is_cut_short_is_worth_another_try() {
    let tokens = MockServer::start().await;
    let token = json!({"access_token": "at", "expires_in": 3600});
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(token))
        .mount(&tokens)
        .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut line, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        let mut piece = vec![0u8; 64 * 1024];
        while !String::from_utf8_lossy(&got).contains("\"raw\"") {
            let n = line.read(&mut piece).await.unwrap();
            got.extend_from_slice(&piece[..n]);
        }
        let start = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
            Content-Length: 200\r\n\r\n{\"id\": \"m1\",";
        line.write_all(start).await.unwrap();
        line.shutdown().await.unwrap();
    });
    let oauth = OAuthClient::new("cid", "secret").with_endpoints(
        format!("{}/auth", tokens.uri()),
        format!("{}/token", tokens.uri()),
    );
    let client = GmailClient::new(oauth, "rt".into())
        .with_base_url(format!("http://127.0.0.1:{port}/gmail/v1/users/me"));
    let raw = b"Message-ID: <a@example.com>\r\n\r\nhi";
    let err = client.send(raw, None).await.unwrap_err();
    assert!(err.is_transient(), "{err:?}");
}
