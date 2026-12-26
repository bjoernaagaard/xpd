use std::sync::Arc;
use std::time::Duration;

use rmcp::task_manager::TaskManager;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::root::{ProjectPolicy, ProjectRoot};
use super::surfaces::CatalogCache;
use super::{
    HostPolicy, HttpSecurityPolicy, LOOPBACK_HOSTS, McpOptions, McpTransport, serve_http_listener,
};

const DEADLINE: Duration = Duration::from_secs(15);

async fn open_subscription(port: u16) -> TcpStream {
    let payload = r#"{"jsonrpc":"2.0","id":1,"method":"subscriptions/listen","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"gate","version":"1"},"io.modelcontextprotocol/clientCapabilities":{}},"notifications":{"resourcesListChanged":true}}}"#;
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2026-07-28\r\n\
         Mcp-Method: subscriptions/listen\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect to MCP HTTP listener");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write subscription request");
    let mut seen = String::new();
    let mut chunk = [0u8; 1024];
    tokio::time::timeout(DEADLINE, async {
        while !seen.contains("notifications/subscriptions/acknowledged") {
            let read = stream
                .read(&mut chunk)
                .await
                .unwrap_or_else(|err| panic!("no acknowledgment ({err}): {seen}"));
            assert!(read > 0, "stream ended without an acknowledgment: {seen}");
            seen.push_str(&String::from_utf8_lossy(&chunk[..read]));
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for acknowledgment: {seen}"));
    stream
}

#[tokio::test(flavor = "multi_thread")]
async fn http_disconnect_releases_the_subscription() {
    let dir = tempfile::TempDir::new().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let options = McpOptions {
        transport: McpTransport::Http,
        host: "127.0.0.1".to_owned(),
        port,
        auth_token: None,
        security: HttpSecurityPolicy {
            host_policy: HostPolicy::Static(
                LOOPBACK_HOSTS.into_iter().map(ToOwned::to_owned).collect(),
            ),
            enforce_origin: true,
            allowed_origins: Vec::new(),
        },
    };
    let policy = Arc::new(ProjectPolicy::Fixed(ProjectRoot::at(dir.path()).unwrap()));
    let catalogs = Arc::new(CatalogCache::new());
    let served = Arc::clone(&catalogs);
    let ct = CancellationToken::new();
    let server_ct = ct.clone();
    let server = tokio::spawn(async move {
        serve_http_listener(
            &listener,
            policy,
            Arc::new(TaskManager::new()),
            served,
            &options,
            &server_ct,
        )
        .await
    });
    let idle = Arc::strong_count(&catalogs);

    let stream = open_subscription(port).await;
    assert!(
        Arc::strong_count(&catalogs) > idle,
        "an open subscription must hold its server"
    );
    drop(stream);
    tokio::time::timeout(DEADLINE, async {
        while Arc::strong_count(&catalogs) > idle {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("closing the stream must end the subscription");
    ct.cancel();
    tokio::time::timeout(DEADLINE, server)
        .await
        .expect("the HTTP server must shut down cleanly")
        .expect("the HTTP server task must not panic")
        .expect("the HTTP server must exit cleanly");
}
